#!/usr/bin/env bash
# 批次 2 收尾复核：cargo fmt 之后再跑 fmt / Rust 全量 / clippy，日志 post/batch2/final-*.log；最后清理 gen/schemas 与 __pycache__
source /workspace/work/env_up.sh
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG"
OUT=$P/ValMoments/docs/rewrite/evidence/round7/post/batch2
rm -f $OUT/.final-done
cd $VMD
step() { local name=$1; shift; { echo "# $(date -u +%FT%TZ) $*" | sed "s#$P/##g"; "$@"; echo "exit=$?"; } > $OUT/$name.log 2>&1; }
step final-fmt nice -n 15 cargo fmt --all -- --check
step final-rust-test nice -n 15 cargo test --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- --test-threads=2
step final-clippy-core nice -n 15 cargo clippy --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- -D clippy::correctness
step final-clippy-workspace nice -n 15 cargo clippy --locked --workspace --all-targets -- -D clippy::correctness
VM_ALLOW_PATH_FFMPEG=1 step final-cmd-test nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio -- commands::tests --test-threads=1
/workspace/.tools/pwsh/pwsh -NoProfile -c "& /workspace/work/round7/psparse.ps1 -Files @('$VMD/scripts/verify.ps1','$VMD/scripts/perf-sample.ps1'); exit \$LASTEXITCODE" > $P/ValMoments/docs/rewrite/evidence/round7/post/pwsh-parse.log 2>&1
echo "exit=$? pwsh 7.7.1 linux-arm64" >> $P/ValMoments/docs/rewrite/evidence/round7/post/pwsh-parse.log
sed -i "s#$P/##" $P/ValMoments/docs/rewrite/evidence/round7/post/pwsh-parse.log
rm -rf $VMD/src-tauri/gen
find $P/ValMoments -name __pycache__ -type d -prune -exec rm -rf {} +
echo done > $OUT/.final-done
