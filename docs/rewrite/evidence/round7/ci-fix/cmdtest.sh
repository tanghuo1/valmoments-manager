#!/usr/bin/env bash
# 用法: cmdtest.sh <日志名> [过滤器]；VM_FFMPEG_DIR 指向严格包装（模拟随包 ffmpeg 限制）
source /workspace/work/env_up.sh >/dev/null 2>&1
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG"
export VM_FFMPEG_DIR=<work>/ffstrict
OUT=<work>/logs; mkdir -p $OUT
F=${2:-commands::tests}
cd $VMD
{ echo "# $(date -u +%FT%TZ) VM_FFMPEG_DIR=ffstrict cargo test --locked -p valmoments-studio --bin valmoments-studio -- $F --test-threads=1"
  nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio -- $F --test-threads=1; echo "exit=$?"; } > $OUT/$1.log 2>&1
rm -rf $VMD/src-tauri/gen
echo done >> $OUT/$1.log
