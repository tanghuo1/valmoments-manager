#!/usr/bin/env bash
# 第七轮批次 3 全量核对（Linux 沙箱）：fmt / Rust 全量 / clippy correctness / 命令层（含 tests_b、tests_c）/ memtrim / 前端（ui_e2e.sh）
# / 空 ID 新脚本 / 查找全链路基准 / Python 工具自测 / pwsh 解析。日志写 batch3/final/，最后删除 gen 与 __pycache__。
source /workspace/work/env_up.sh
export TAURI_CONFIG="$VM_SANDBOX_TAURI_CONFIG"
B=$P/ValMoments/docs/rewrite/evidence/round7/batch3
OUT=$B/final
mkdir -p $OUT
rm -f $OUT/.done
cd $VMD
step() { local name=$1; shift; { echo "# $(date -u +%FT%TZ) $*" | sed "s#$P/##g"; "$@"; echo "exit=$?"; } > $OUT/$name.log 2>&1; sed -i "s#$P/##g" $OUT/$name.log; }
step fmt nice -n 15 cargo fmt --all -- --check
step rust-test nice -n 15 cargo test --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- --test-threads=2
step clippy-core nice -n 15 cargo clippy --locked -p vm-core -p vm-library -p vm-media -p vm-jobs -p vmtest -- -D clippy::correctness
step clippy-workspace nice -n 15 cargo clippy --locked --workspace --all-targets -- -D clippy::correctness
VM_ALLOW_PATH_FFMPEG=1 VM_EVIDENCE_DIR=$B/C step cmd-test nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio -- commands::tests --test-threads=1
# B 的两项证据单独再写一份到 B/（同一套测试；commands::tests 过滤器已包含 tests_b）
cp -f $B/C/b-workbench-matrix.json $B/B/ 2>/dev/null; cp -f $B/C/b-kills-template.json $B/B/ 2>/dev/null; rm -f $B/C/b-*.json
step memtrim-test nice -n 15 cargo test --locked -p valmoments-studio --bin valmoments-studio -- memtrim::tests --test-threads=1
bash /workspace/work/ui_e2e.sh $OUT/ui > $OUT/ui_e2e.log 2>&1
cd /workspace/.tools/uibuild
export PLAYWRIGHT_BROWSERS_PATH=/workspace/.tools/pw
step null-id-recover nice -n 10 node e2e/null-id-recover.cjs $OUT/ui/null-id
step search-bench nice -n 10 node e2e/search-bench.cjs $B/A/searchtrace $B/A/search-bench
cd $VMD
step py-exit-residue python3 scripts/test_exit_residue_check.py
step py-export-ab env VM_ALLOW_PATH_FFMPEG=1 python3 scripts/test_export_ab.py
/workspace/.tools/pwsh/pwsh -NoProfile -c "& /workspace/work/b3/psparse.ps1 -Files @('$VMD/scripts/verify.ps1','$VMD/scripts/perf-sample.ps1','$VMD/scripts/minrestore-check.ps1','$VMD/scripts/foreground-ab.ps1','$VMD/scripts/case-merge.ps1','$VMD/scripts/case-merge.selftest.ps1'); exit \$LASTEXITCODE" > $OUT/pwsh-parse.log 2>&1
echo "exit=$? pwsh 7.7.1 linux-arm64" >> $OUT/pwsh-parse.log
sed -i "s#$P/##g" $OUT/pwsh-parse.log
step pwsh-case-merge /workspace/.tools/pwsh/pwsh -NoProfile -File $VMD/scripts/case-merge.selftest.ps1
rm -rf $VMD/src-tauri/gen
find $P/ValMoments -name __pycache__ -type d -prune -exec rm -rf {} +
echo done > $OUT/.done
