#!/usr/bin/env bash
# Windows 交叉检查（cargo check 级别，不链接、不运行）
source /workspace/work/env_up.sh
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG"
OUT=$P/ValMoments/docs/rewrite/evidence/round7/post
cd $VMD
step() { local name=$1; shift; { echo "# $(date -u +%FT%TZ) $*"; "$@"; echo "exit=$?"; } > $OUT/$name.log 2>&1; }
step win-check-lib nice -n 15 cargo check --locked --target x86_64-pc-windows-msvc -p vm-core -p vm-library -p vm-media -p vm-jobs --tests
step win-check-studio nice -n 15 cargo check --locked --target x86_64-pc-windows-msvc -p valmoments-studio --tests
echo done > $OUT/.win-done
