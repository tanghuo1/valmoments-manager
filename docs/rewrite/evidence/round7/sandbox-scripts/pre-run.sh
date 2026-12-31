#!/usr/bin/env bash
source /workspace/work/env_up.sh
export CARGO_TARGET_DIR=/workspace/work/round7/pre-target
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG"
OUT=/workspace/projects/12a20d23-139d-4091-98fc-1b0513ac02a9/ValMoments/docs/rewrite/evidence/round7/pre
mkdir -p $OUT
cd /workspace/work/round7/pre-extra
{ echo "# pre-fix review6_ library, source 99cb3e9a + stage-six.py, $(date -u +%FT%TZ), CARGO_TARGET_DIR=$CARGO_TARGET_DIR"; nice -n 15 cargo test --locked -p vm-library --lib review6_ -- --nocapture --test-threads=1; echo "exit=$?"; } > $OUT/review6-lib.log 2>&1
{ echo "# pre-fix review6_rc command layer, $(date -u +%FT%TZ)"; nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio review6_rc -- --nocapture --test-threads=1; echo "exit=$?"; } > $OUT/review6-cmd.log 2>&1
echo done > /workspace/work/round7/pre-run.done
