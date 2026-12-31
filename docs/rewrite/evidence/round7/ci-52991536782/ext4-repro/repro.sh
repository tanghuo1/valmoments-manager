#!/usr/bin/env bash
# 在 ext4 回环盘上复现 linux-tests 的 v2_scan_replace_rolls_back_as_a_unit 失败（需 sudo；只用临时目录与合成字节）
# 用法: repro.sh <vm-library 测试二进制>
set -u; B=$1
truncate -s 1G /tmp/e4.img && sudo mkfs.ext4 -q -F /tmp/e4.img && sudo mkdir -p /mnt/e4 && sudo mount -o loop /tmp/e4.img /mnt/e4 && sudo chown "$(id -u)" /mnt/e4
mkdir -p /mnt/e4/t /tmp/ovt
python3 - <<'PY'
import os
os.makedirs('/mnt/e4/t/inode',exist_ok=True); f='/mnt/e4/t/inode/a.mp4'; n=0
for i in range(200):
    open(f,'wb').write(b'x'*300000); a=os.stat(f).st_ino; os.remove(f)
    open(f,'wb').write(b'y'*300000); n+=os.stat(f).st_ino==a; os.remove(f)
print('ext4 删后同名新建复用 inode', n, '/ 200')
PY
for fs in /mnt/e4/t /tmp/ovt; do p=0; f=0; for i in $(seq 10); do
  if TMPDIR=$fs "$B" reconnect::tests::v2_scan_replace_rolls_back_as_a_unit --exact >/dev/null 2>&1; then p=$((p+1)); else f=$((f+1)); fi; done
  echo "$fs 单项 10 次：通过 $p 失败 $f"; done
TMPDIR=/mnt/e4/t "$B" 2>&1 | grep 'test result'
