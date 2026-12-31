#!/usr/bin/env bash
# 第七轮批次 1 修后全量核对（开发副本），日志写入 evidence/round7/post/
source /workspace/work/env_up.sh
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG"
OUT=$P/ValMoments/docs/rewrite/evidence/round7/post
mkdir -p $OUT
cd $VMD
step() { local name=$1; shift; { echo "# $(date -u +%FT%TZ) $*"; "$@"; echo "exit=$?"; } > $OUT/$name.log 2>&1; }
step fmt nice -n 15 cargo fmt --all -- --check
step rust-test nice -n 15 cargo test --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- --test-threads=2
step review6-lib nice -n 15 cargo test --locked -p vm-library --lib review6_ -- --nocapture --test-threads=1
VM_ALLOW_PATH_FFMPEG=1 step cmd-test nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio -- commands::tests --test-threads=1 --nocapture
step review6-cmd nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio review6_rc -- --nocapture --test-threads=1
step clippy-core nice -n 15 cargo clippy --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- -D clippy::correctness
step clippy-workspace nice -n 15 cargo clippy --locked --workspace --all-targets -- -D clippy::correctness
VM_TEST_OTHER_DEVICE=/workspace/work/round7/xdev step cross-device nice -n 15 cargo test --locked -p vm-library --lib w3_cross_device -- --ignored --nocapture
step win-check-lib nice -n 15 cargo check --locked --target x86_64-pc-windows-msvc -p vm-core -p vm-library -p vm-media -p vm-jobs --tests
step win-check-studio nice -n 15 cargo check --locked --target x86_64-pc-windows-msvc -p valmoments-studio --tests
echo done > $OUT/.done
