#!/usr/bin/env bash
# Windows 交叉检查（cargo check 级别）：资源编译用 llvm-rc 外观的 zig rc 包装（embed-resource 识别为 LLVM-RC）
source /workspace/work/env_up.sh
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG"
export RC_x86_64_pc_windows_msvc=/workspace/.tools/bin/llvm-rc-zig
unset WINDRES
OUT=${1:-$P/ValMoments/docs/rewrite/evidence/round7/post/batch2}
mkdir -p $OUT
cd $VMD
step() { local name=$1; shift; { echo "# $(date -u +%FT%TZ) RC=$RC_x86_64_pc_windows_msvc $*"; "$@"; echo "exit=$?"; } > $OUT/$name.log 2>&1; }
step win-check-studio nice -n 15 cargo check --locked --target x86_64-pc-windows-msvc -p valmoments-studio --tests
step win-check-lib nice -n 15 cargo check --locked --target x86_64-pc-windows-msvc -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest --tests
echo done > $OUT/.win-done
