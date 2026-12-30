"""第六轮 V5 扩展：在完整 Windows 证据的临时副本上逐次只改一个性能附件（或清单），重建清单后跑台账。
审核包 audit-perf5.py 的四组（normal / 首帧 1 条 / 查询 1 条 / 内存 1 点）+ 重复、少一条、重排、非数值、摘要篡改、
合法舍入、内存乱序、空闲采样截短、跨运行清单。只读临时副本，不改原产物。

用法：python audit_perf6.py <docs/rewrite> <产物根目录> <输出.json>
"""
import csv
import json
import random
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

docs, art, out = map(Path, sys.argv[1:])
src = art / 'studio-windows' / 'artifacts' / 'verify'


def read(p):
    return json.loads(p.read_text(encoding='utf-8-sig'))


def write(p, v):
    p.write_text(json.dumps(v, ensure_ascii=False, indent=1), encoding='utf-8')


m = read(src / 'evidence-manifest.json')
args = [m['commit'], str(m['run_id']), str(m['run_attempt'])]


def mod_samples(f, fn):
    def g(root):
        p = next(root.rglob(f))
        write(p, fn(read(p)))
    return g


def play(fn):
    return mod_samples('play01-diag.json', fn)


def q(fn):
    return mod_samples('search10k.json', fn)


def k(d, key, v):
    d[key] = v
    return d


def dup_play(d):
    d['samples'][1] = dict(d['samples'][0])
    return d


def shuffled(d):
    random.Random(7).shuffle(d['samples_ms'])
    return d


def nonnum(d):
    d['samples_ms'][3] = 'x'
    return d


def tamper(d):
    d['p50_ms'] = d['p50_ms'] + 1
    return d


def rounding(d):
    d['p50_ms'] = round(d['p50_ms'], 2)
    d['p95_ms'] = round(d['p95_ms'], 2)
    return d


def swap_mem(d):
    d[100], d[101] = d[101], d[100]
    return d


# (名称, 修改, 指标场景, 预期：True=应保留达标且退出 0；False=应撤销达标且退出非零)
CASES = [
    ('normal', None, '切换视频', True),
    ('one_frame_only', play(lambda d: k(d, 'samples', d['samples'][:1])), '切换视频', False),
    ('one_query_only', q(lambda d: k(d, 'samples_ms', d['samples_ms'][:1])), '组合查询', False),
    ('one_memory_point', mod_samples('perf02-memory.json', lambda d: d[:1]), '压力恢复', False),
    ('play_minus_one', play(lambda d: k(d, 'samples', d['samples'][:-1])), '切换视频', False),
    ('play_duplicate', play(dup_play), '切换视频', False),
    ('query_nonnumeric', q(nonnum), '组合查询', False),
    ('query_summary_tampered', q(tamper), '组合查询', False),
    ('query_reordered_legal', q(shuffled), '组合查询', True),
    ('query_rounding_legal', q(rounding), '组合查询', True),
    ('memory_out_of_order', mod_samples('perf02-memory.json', swap_mem), '压力恢复', False),
    ('idle_truncated', mod_samples('perf01-idle.json', lambda d: k(d, 'samples', d['samples'][:10])), '静置', False),
    ('cross_run_manifest', 'cross_run', '切换视频', False),
]
tests = []
for name, fn, metric, good in CASES:
    with tempfile.TemporaryDirectory() as td:
        root = Path(td) / 'verify'
        dest = Path(td) / 'results'
        shutil.copytree(src, root)
        margs = list(args)
        if fn == 'cross_run':
            margs[1] = str(int(margs[1]) + 1)  # 清单写成另一次运行
        elif fn:
            fn(root)
        subprocess.run([sys.executable, '-I', '-B', '-X', 'utf8', str(docs / 'tools/evidence_manifest.py'), str(root), *margs, m['platform'], m['job']],
                       capture_output=True, check=True)
        r = subprocess.run([sys.executable, '-I', '-B', '-X', 'utf8', str(docs / 'ledger.py'), str(root), str(dest), *args], capture_output=True)
        with (dest / 'benchmarks.csv').open(encoding='utf-8-sig') as f:
            rows = [{'metric': s[2], 'received': s[12], 'judgement': s[19]} for s in list(csv.reader(f))[1:] if s[0] == metric and s[7].startswith('Rust')]
        passed = any('达标' in x['judgement'] and '未达标' not in x['judgement'] for x in rows)
        ok = (r.returncode == 0 and passed) if good else (r.returncode != 0 and not passed)
        tests.append(dict(case=name, expect_pass=good, exit=r.returncode, rows=rows, ok=ok))
        print(name, r.returncode, ok, rows[:1])
write(out, tests)
sys.exit(0 if all(t['ok'] for t in tests) else 1)
