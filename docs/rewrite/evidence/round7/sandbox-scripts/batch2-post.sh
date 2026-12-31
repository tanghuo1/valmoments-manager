#!/usr/bin/env bash
# 第七轮批次 2（W6 + 批次 1 遗留）修后全量核对（开发副本），日志写入 evidence/round7/post/batch2/（W6 复跑写 post/）
source /workspace/work/env_up.sh
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG"
E=$P/ValMoments/docs/rewrite/evidence/round7
OUT=$E/post/batch2
mkdir -p $OUT
rm -f $OUT/.done
D=$P/ValMoments/docs/rewrite
R=$P/files/review6/repro
A=/workspace/work/art52768434755
cd $VMD
step() { local name=$1; shift; { echo "# $(date -u +%FT%TZ) $*" | sed "s#$P/##g"; "$@"; echo "exit=$?"; } > $OUT/$name.log 2>&1; }
step fmt nice -n 15 cargo fmt --all -- --check
step rust-test nice -n 15 cargo test --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- --test-threads=2
step review6-lib nice -n 15 cargo test --locked -p vm-library --lib review6_ -- --nocapture --test-threads=1
VM_ALLOW_PATH_FFMPEG=1 step cmd-test nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio -- commands::tests --test-threads=1 --nocapture
step review6-cmd nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio review6_rc -- --nocapture --test-threads=1
step cmd-ttl nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio cmd_w5_confirm_token_expires_after_10_minutes -- --nocapture --test-threads=1
step vmtest-w6 nice -n 15 cargo test --locked -p vmtest w6_ -- --nocapture --test-threads=1
step clippy-core nice -n 15 cargo clippy --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- -D clippy::correctness
step clippy-workspace nice -n 15 cargo clippy --locked --workspace --all-targets -- -D clippy::correctness
VM_TEST_OTHER_DEVICE=/workspace/work/round7/xdev step cross-device nice -n 15 cargo test --locked -p vm-library --lib w3_cross_device -- --ignored --nocapture
step vmtest-release nice -n 15 cargo build --locked --release -p vmtest
VM=/workspace/.vmtarget/release/vmtest
# W6：审核包脚本同输入复跑（修后）+ 逐项核对（原因、退出码、原始次数、判定）
{ echo "# $(date -u +%FT%TZ) 修后（开发副本），vmtest release Linux aarch64，产物 run 52768434755"; python3 -B $R/w6-bench.py $VM $E/post/w6-bench.json $D $A; echo "exit=$?"; } > $E/post/w6-bench.log 2>&1
{ echo "# $(date -u +%FT%TZ) w6-verify.py"; python3 -B $E/sandbox-scripts/w6-verify.py $VM $D $A $E/pre/w6-bench.json $E/post/w6-verify.json; echo "exit=$?"; } > $E/post/w6-verify.log 2>&1
# 历史回归（台账、审计、交叉核对）
bash /workspace/work/round7/w6-regress.sh $D $VM $VMD/tools/vmtest/src/bench.rs $OUT/regress
# Windows 交叉检查（资源编译用 llvm-rc 外观的 zig rc）
step win-check-studio nice -n 15 cargo check --locked --target x86_64-pc-windows-msvc -p valmoments-studio --tests
step win-check-lib nice -n 15 cargo check --locked --target x86_64-pc-windows-msvc -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest --tests
# 前端（bench.ts 有改动）：svelte-check、构建、vitest、e2e、independent-r4/r3、audit-offline
bash /workspace/work/ui_e2e.sh $OUT/ui
# 清理：Tauri 构建脚本生成的 gen/schemas（原仓库没有）与 Python 缓存
rm -rf $VMD/src-tauri/gen
find $P/ValMoments -name __pycache__ -type d -prune -exec rm -rf {} +
echo done > $OUT/.done
