"""第七轮 W6 修后逐项核对（审核包 repro/w6-bench.py 的同一组输入与变异，另记原因、退出码、原始次数与判定）。

用法：python3 -B w6-verify.py <vmtest> <docs/rewrite> <产物根目录> <修前 w6-bench.json> <输出.json>
只在临时副本里变异，不改原产物。每个变异要求：Rust 端（适用时）非零退出且失败用例与原因关键词正确；台账非零退出、
受影响的指标行仍在（行数与修前一致）且判定不是「达标」、证据问题里有对应原因；合格对照两端通过，且相关行的
原始次数与判定和修前对照逐字一致（不能因为行消失而算通过）。
"""
import csv
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

exe, docs, art, pre_json, out = map(lambda x: Path(x).resolve(), sys.argv[1:6])
src = art / 'studio-windows/artifacts/verify'
sys.dont_write_bytecode = True
sys.path.insert(0, str(docs / 'tools'))
import bench_protocol as BP  # noqa: E402


def rd(p):
    return json.loads(p.read_text(encoding='utf-8-sig'))


def wr(p, v):
    p.write_text(json.dumps(v, indent=1, ensure_ascii=False), encoding='utf8')


def py(*args):
    return subprocess.run([sys.executable, '-I', '-B', '-X', 'utf8', *map(str, args)], capture_output=True, timeout=120)


manifest = rd(src / 'evidence-manifest.json')
ver = [str(manifest[k]) for k in ['commit', 'run_id', 'run_attempt']]
pre = {x['case']: x for x in rd(pre_json)}
# 变异 → (指标, Rust 期望失败用例, Rust 原因关键词, 台账原因关键词, 台账原因所属用例)
EXPECT = {
    'control': ('压力恢复', [], None, None, None),
    'one_clip_300': ('压力恢复', ['PERF-02.ci'], '轮转表', '轮转表', 'PERF-02.ci'),
    'all_cancel_round1': ('压力恢复', ['PERF-02.ci'], '第 2 轮取消 0/5', '第 2 轮取消 0 条', 'PERF-02.ci'),
    'recovery_512_mib': ('压力恢复', ['PERF-02.ci'], '第 2 轮恢复内存 512.0 MiB', '第 2 轮恢复均值：摘要', 'PERF-02.ci'),
    'first_frame_8': ('切换视频', ['PLAY-01.diag'], '样本自报首帧期望第 8 帧', '样本自报首帧期望第 8 帧', 'PLAY-01.diag'),
    'query_five_fakes': ('组合查询', None, None, '查询序列与协议', 'BENCH.query_10k'),
    'play_summary_p95': ('切换视频', None, None, 'p95_ms 附件 39.5 / 摘要 4999.0', 'PLAY-01.diag'),
}
result = []
for case, (metric, rust_want, rust_why, led_why, led_case) in EXPECT.items():
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / 'verify'
        dest = Path(tmp) / 'ledger'
        analysis = Path(tmp) / 'analyzed'
        shutil.copytree(src, root)
        fp = next(root.rglob('play01-diag.json'))
        fm = next(root.rglob('perf02-memory.json'))
        play, mem = rd(fp), rd(fm)
        p = play['perf02']
        marks = {x['name']: x['t'] for x in p['marks']}
        if case == 'one_clip_300':
            for row in p['switches']:
                for field in ('clip_id', 'opened', 'expect', 'got'):
                    row[field] = p['switches'][0][field]
            wr(fp, play)
        elif case == 'all_cancel_round1':
            for row in p['cancels']:
                row['round'] = 1
            wr(fp, play)
        elif case == 'recovery_512_mib':
            for row in mem:
                if marks['round2_recovery_start'] <= row['t'] <= marks['round2_recovery_end']:
                    row['ws'] = 512 * 1048576
            wr(fm, mem)
        elif case == 'first_frame_8':
            for row in play['samples']:
                row['code']['frame'] = row['expect_frame'] = 8
            wr(fp, play)
        elif case == 'query_five_fakes':
            f = next(root.rglob('search10k.json'))
            q = rd(f)
            q['query_sequence'] = ['dummy' + str(i % 5) for i in range(50)]
            wr(f, q)
        elif case == 'play_summary_p95':
            f = fp.parent / 'summary.json'
            s = rd(f)
            next(c for c in s['cases'] if c['id'] == 'PLAY-01.diag')['metrics']['p95_ms'] = 4999.0
            wr(f, s)
        problems = BP.check_play(play)[0] + BP.check_perf02(play, mem, 4)[0]
        if case == 'query_five_fakes':
            problems += BP.check_search(q)[0]
        rc, fail, reasons = None, [], {}
        if rust_want is not None:
            r = subprocess.run([str(exe), 'analyze-bench', str(fp), str(fm), str(analysis), '0', '4'], capture_output=True, timeout=45)
            rc = r.returncode
            cs = rd(analysis / 'bench-cases.json')['cases']
            fail = sorted(x['id'] for x in cs if x['status'] != 'PASS')
            reasons = {x['id']: x['actual'] for x in cs if x['status'] != 'PASS'}
        py(docs / 'tools/evidence_manifest.py', root, *ver, manifest['platform'], manifest['job']).check_returncode()
        r = py(docs / 'ledger.py', root, dest, *ver)
        info = json.loads((dest / 'ledger.json').read_text(encoding='utf-8'))
        with (dest / 'benchmarks.csv').open(encoding='utf-8-sig', newline='') as f:
            rows = [x[2:3] + x[12:18] + x[19:20] for x in list(csv.reader(f))[1:] if x[0] == metric and x[7].startswith('Rust')]
        good = any('达标' in x[-1] and '未达标' not in x[-1] for x in rows)
        led_probs = {x['case']: x['problem'] for x in info['evidence_problems']}
        checks = {'rows_present': len(rows) == len(pre[case]['rows']) and len(rows) > 0}
        if case == 'control':
            checks.update(rust_rc0=rc == 0, rust_no_fail=not fail, python_clean=not problems, ledger_rc0=r.returncode == 0,
                          ledger_no_problem=not led_probs and not info.get('csv_consistency_problems'),
                          rows_same_as_pre=rows == pre[case]['rows'], verdict_good=good)
        else:
            if rust_want is not None:
                checks.update(rust_nonzero=rc not in (None, 0), rust_failed_ids=fail == sorted(rust_want),
                              rust_reason=all(rust_why in reasons.get(i, '') for i in rust_want))
            checks.update(ledger_exit3=r.returncode == 3, ledger_reason=led_why in led_probs.get(led_case, ''),
                          verdict_not_good=not good, verdict_invalid=all('证据无效' in x[-1] for x in rows if x[-1] != 'NOT_RUN'),
                          counts_withdrawn=all(x[1] in ('未知', 'NOT_RUN') for x in rows))
        ok = all(checks.values())
        result.append(dict(case=case, rust_rc=rc, rust_failed=fail, rust_reasons={k: v[-260:] for k, v in reasons.items()},
                           python_problems=problems[:3], ledger_rc=r.returncode, ledger_problems=led_probs, rows=rows,
                           pre_rows=pre[case]['rows'], pre_ledger_rc=pre[case]['ledger_rc'], checks=checks, ok=ok))
        print(case, 'rust', rc, fail, 'ledger', r.returncode, 'ok' if ok else f'FAIL {[k for k, v in checks.items() if not v]}', flush=True)
wr(out, result)
print(f"W6 逐项核对 {sum(x['ok'] for x in result)}/{len(result)}")
sys.exit(int(not all(x['ok'] for x in result)))
