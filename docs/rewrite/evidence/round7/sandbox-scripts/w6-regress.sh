#!/usr/bin/env bash
# 用法：w6-regress.sh <docs/rewrite> <vmtest 可执行> <bench.rs> <输出目录>
D=$1; VM=$2; RS=$3; O=$4; mkdir -p $O
R=/workspace/projects/12a20d23-139d-4091-98fc-1b0513ac02a9/files/review6/repro
A=/workspace/work/art52768434755
T=$D/tools
SHA=99cb3e9aeed7c61c273b6c1f9bab89b9c0ed802e
run() { local n=$1; shift; { echo "# $(date -u +%FT%TZ) $*" | sed "s#/workspace/projects/12a20d23-139d-4091-98fc-1b0513ac02a9/##g"; nice -n 10 "$@"; echo "exit=$?"; } > $O/$n.log 2>&1; }
run ledger-recalc python3 $D/ledger.py $A $O/recalc $SHA 52768434755 1 --generator $SHA
run verify-ci python3 $R/verify-ci.py $A $O/recalc $O/verified.json
run check-real python3 $R/check-real.py $A $O/verified.json $O/real.json
run ledger-selftest python3 $T/ledger_selftest.py $O/self.json
run audit-gate python3 $R/audit-gate.py $D/ledger.py $O/gate.json
run audit-ledger3 python3 $R/audit-ledger3.py $D/ledger.py $A $O/omission.json
run check-audit-ledger3 python3 $T/check_audit_ledger3.py $O/omission.json $O/verdict.json
run audit-paths4 python3 $R/audit-paths4.py $D $A $O/paths.json
run audit-perf5 python3 $R/audit-perf5.py $D $A $O/perf5.json
run audit-perf6 python3 $T/audit_perf6.py $D $A $O/perf6.json
run retest-bench python3 $R/retest-bench.py $VM $RS $O/bench.json
run bench-crosscheck python3 $T/bench_crosscheck.py $VM $RS $O/cross.json
echo done > $O/.done
