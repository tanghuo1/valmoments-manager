#!/usr/bin/env python3
"""台账生成器自检（S7）：在临时目录构造各种来源不明或过期的证据，确认 ledger.py 一律拒收；
再用一份合格证据做正向对照。用法：python3 docs/rewrite/tools/ledger_selftest.py [结果.json]，任一失败退出 1。"""
import csv
import importlib.util
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location('ledger', os.path.join(HERE, '..', 'ledger.py'))
L = importlib.util.module_from_spec(spec)
spec.loader.exec_module(L)
MAN = os.path.join(HERE, 'evidence_manifest.py')
C = 'a' * 40
results = []


def check(case, ok, actual):
    results.append({'case': case, 'status': 'PASS' if ok else 'FAIL', 'actual': actual})


def summary(d, cases, **kw):
    os.makedirs(d, exist_ok=True)
    s = {'suite': 'Core', 'cases': cases}
    s.update(kw)
    json.dump(s, open(os.path.join(d, 'summary.json'), 'w', encoding='utf-8'))


def manifest(d, commit=C, run='100', attempt='1', platform='windows', job='windows'):
    subprocess.run([sys.executable, MAN, d, commit, run, attempt, platform, job], check=True, capture_output=True)


PASS_CASE = [{'id': 'X.ok', 'status': 'PASS', 'expected': '', 'actual': 'fixture'}]

with tempfile.TemporaryDirectory() as td:
    def accepted(root, run='100', attempt='1'):
        cases, used, ign = L.load_summaries(root, C, run, attempt)
        return used, ign

    # 正向对照：清单齐全、提交一致、dirty=false
    r = os.path.join(td, 'good'); summary(os.path.join(r, 'v'), PASS_CASE, commit=C, dirty=False); manifest(os.path.join(r, 'v'))
    used, _ = accepted(r)
    check('positive_control', len(used) == 1, used)

    for name, kw in [('no_commit', {'dirty': False}), ('no_dirty', {'commit': C}), ('dirty_null', {'commit': C, 'dirty': None}),
                     ('dirty_true', {'commit': C, 'dirty': True}), ('other_commit_summary', {'commit': 'b' * 40, 'dirty': False}),
                     ('inject_dir', {'commit': C, 'dirty': False, 'inject': 'fail_assert'}),
                     ('synthetic_dir', {'commit': C, 'dirty': False, 'synthetic': True})]:
        r = os.path.join(td, name); summary(os.path.join(r, 'v'), PASS_CASE, **kw); manifest(os.path.join(r, 'v'))
        used, ign = accepted(r)
        check(name, not used, ign[-1:] if ign else '被采信')

    # 没有清单
    r = os.path.join(td, 'no_manifest'); summary(os.path.join(r, 'v'), PASS_CASE, commit=C, dirty=False)
    used, _ = accepted(r); check('no_manifest', not used, used)
    # 清单来自别的运行 / 旧的重试 / 别的提交
    for name, mk in [('wrong_run', {'run': '99'}), ('old_attempt', {'attempt': '1'}), ('manifest_other_commit', {'commit': 'c' * 40})]:
        r = os.path.join(td, name); summary(os.path.join(r, 'v'), PASS_CASE, commit=C, dirty=False); manifest(os.path.join(r, 'v'), **mk)
        used, _ = accepted(r, attempt='2' if name == 'old_attempt' else '1')
        check(name, not used, used)
    # 清单写好后文件被改（附件不符）、文件缺失
    r = os.path.join(td, 'tampered'); summary(os.path.join(r, 'v'), PASS_CASE, commit=C, dirty=False); manifest(os.path.join(r, 'v'))
    summary(os.path.join(r, 'v'), [{'id': 'X.ok', 'status': 'PASS', 'expected': '', 'actual': 'changed'}], commit=C, dirty=False, extra=1)
    used, _ = accepted(r); check('tampered_after_manifest', not used, used)
    r = os.path.join(td, 'missing_attachment'); summary(os.path.join(r, 'v'), PASS_CASE, commit=C, dirty=False)
    with open(os.path.join(r, 'v', 'media-cases.json'), 'w') as f:
        f.write('{}')
    manifest(os.path.join(r, 'v')); os.remove(os.path.join(r, 'v', 'media-cases.json'))
    ver, _, ign = L.load_manifests(r, C, '100', '1')
    check('missing_attachment_reported', any('缺失' in x[1] for x in ign), ign)
    # 同一作业的重复清单：只采信一份
    r = os.path.join(td, 'duplicate'); 
    for k in ('a', 'b'):
        summary(os.path.join(r, k), PASS_CASE, commit=C, dirty=False); manifest(os.path.join(r, k))
    used, ign = accepted(r)
    check('duplicate_manifest', len(used) == 1 and any('重复' in x[1] for x in ign), {'used': used})

    # 媒体耗时：不同提交目录里的 987654 ms 不得进入性能表；已采信目录里的才进
    r = os.path.join(td, 'media')
    summary(os.path.join(r, 'old'), PASS_CASE, commit='b' * 40, dirty=False)
    json.dump({'environment': {'export_timings': [{'name': '单片拉伸 a fixture', 'millis': 987654}]}}, open(os.path.join(r, 'old', 'media-cases.json'), 'w'))
    manifest(os.path.join(r, 'old'), commit='b' * 40)
    summary(os.path.join(r, 'new'), [{'id': 'PLAY-01.diag', 'status': 'FAIL', 'expected': '', 'actual': '收到 49/50',
                                      'metrics': {'planned': 50, 'received': 49, 'ok': 49, 'failed': 0, 'missing': 1}}], commit=C, dirty=False)
    json.dump({'environment': {'export_timings': [{'name': '单片拉伸 a fixture', 'millis': 1234}]}}, open(os.path.join(r, 'new', 'media-cases.json'), 'w'))
    manifest(os.path.join(r, 'new'))
    out = os.path.join(td, 'out'); os.makedirs(out)
    cases, _, _ = L.load_summaries(r, C, '100', '1')
    L.bench(cases, r, C, '100', out, '1')
    rows = list(csv.DictReader(open(os.path.join(out, 'benchmarks.csv'), encoding='utf-8-sig')))
    vals = ' '.join(x['中位数或汇总值'] for x in rows)
    check('stale_media_timing_excluded', '987654' not in vals and '1234' in vals, vals[:200])
    rr = next(x for x in rows if x['场景'] == '切换视频' and 'H.264' in x['样本'] and x['版本'].startswith('Rust'))
    got = {k: rr[k] for k in ('实测总次数', '失败次数', '缺失次数', '判定')}
    check('49_success_1_missing', got['实测总次数'] == '49' and got['失败次数'] == '0' and got['缺失次数'] == '1' and '未达标' in got['判定'], got)
    # 只有文字没有结构化次数 → 未知
    r2 = os.path.join(td, 'textonly')
    summary(os.path.join(r2, 'v'), [{'id': 'PLAY-01.diag', 'status': 'FAIL', 'expected': '', 'actual': '收到 49/50，缺 1 次'}], commit=C, dirty=False)
    manifest(os.path.join(r2, 'v'))
    out2 = os.path.join(td, 'out2'); os.makedirs(out2)
    cases, _, _ = L.load_summaries(r2, C, '100', '1')
    L.bench(cases, r2, C, '100', out2, '1')
    rows = list(csv.DictReader(open(os.path.join(out2, 'benchmarks.csv'), encoding='utf-8-sig')))
    rr = next(x for x in rows if x['场景'] == '切换视频' and 'H.264' in x['样本'] and x['版本'].startswith('Rust'))
    check('text_only_counts_unknown', rr['实测总次数'] == '未知' and rr['失败次数'] == '未知', {k: rr[k] for k in ('实测总次数', '失败次数', '缺失次数')})

fail = [r for r in results if r['status'] != 'PASS']
for r in results:
    print(f"[{r['status']}] LEDGER.{r['case']}: {json.dumps(r['actual'], ensure_ascii=False)[:200]}")
print(f'台账自检：{len(results) - len(fail)}/{len(results)} 通过')
if len(sys.argv) > 1:
    json.dump(results, open(sys.argv[1], 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
sys.exit(1 if fail else 0)
