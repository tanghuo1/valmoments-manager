"""同一组合格与拒绝样本交给两端：vmtest analyze-bench（Rust 判定）与 bench_protocol.py（台账重算），结论必须一致。
样本由 vmtest bench-fixture 生成（合格样本 + bench.rs 里的每一种注入）。阈值类注入（内存、CPU、逐轮增长、退出残留）
属于「测了但不达标」而不是「证据无效」，台账侧不判，列为 threshold，只要求 Rust 端拒绝。

用法：python bench_crosscheck.py <vmtest 可执行文件> <bench.rs> <输出.json>
"""
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench_protocol as BP  # noqa: E402

exe, rs, dest = sys.argv[1:4]
src = Path(rs).read_text(encoding='utf-8-sig').split('pub fn inject(', 1)[-1].split('#[cfg(test)]')[0]
names = re.findall(r'^\s*"([a-z_0-9]+)"\s*=>', src, re.M)
results = []
for case in ['control'] + names:
    with tempfile.TemporaryDirectory() as td:
        d = Path(td)
        r = subprocess.run([exe, 'bench-fixture', str(d)] + ([case] if case != 'control' else []), capture_output=True)
        if r.returncode:
            raise SystemExit(f'{case}: bench-fixture 失败 {r.stderr[:200]!r}')
        play = json.loads((d / 'bench-play.json').read_text(encoding='utf-8-sig'))
        mem = json.loads((d / 'perf-samples.json').read_text(encoding='utf-8-sig'))
        r = subprocess.run([exe, 'analyze-bench', str(d / 'bench-play.json'), str(d / 'perf-samples.json'), str(d / 'out'), '0', '4'], capture_output=True)
        out = json.loads((d / 'out' / 'bench-cases.json').read_text(encoding='utf-8-sig'))
        rust_fail = sorted(c['id'] for c in out['cases'] if c['status'] != 'PASS')
        p1, _ = BP.check_play(play)
        p2, _ = BP.check_perf02(play, mem)
        py_reject = bool(p1 or p2)
        rust_reject = bool(rust_fail) or r.returncode != 0
        # Rust 只因阈值（不因证据）拒绝的注入：台账不判证据无效是正确的
        threshold_only = rust_reject and not py_reject and all(c['id'] == 'PERF-03.ci' for c in out['cases'] if c['status'] != 'PASS')
        ok = (not rust_reject and not py_reject) if case == 'control' else (rust_reject and (py_reject or threshold_only))
        results.append({'case': case, 'rust_failed': rust_fail, 'rust_exit': r.returncode, 'ledger_problems': (p1 + p2)[:3],
                        'threshold_only': threshold_only, 'ok': ok})
Path(dest).write_text(json.dumps({'protocol': BP.PROTOCOL, 'cases': results}, ensure_ascii=False, indent=1), encoding='utf-8')
bad = [x['case'] for x in results if not x['ok']]
print(f"交叉核对 {len(results)} 组（含合格对照），两端一致 {len(results) - len(bad)}；不一致：{bad}")
sys.exit(1 if bad else 0)
