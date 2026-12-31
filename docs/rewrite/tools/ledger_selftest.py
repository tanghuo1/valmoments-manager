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
import bench_protocol as BP  # noqa: E402  （ledger 已把 tools 加进 sys.path）
BPF = BP.good_fixture()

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

    # ---------------- T4：证据依赖。两个套件目录：media（依赖 media-cases.json）与 core（依赖 core.test.log）
    def two_suites(r, drop=None, damage=None, extra_missing=None):
        for sub, cases, att in [('media', [{'id': 'MED-03.x', 'status': 'PASS', 'evidence': 'media-cases.json'}], 'media-cases.json'),
                                ('core', [{'id': 'TEST.core.x', 'status': 'PASS', 'evidence': 'core.test.log'}], 'core.test.log')]:
            d = os.path.join(r, 'v', sub)
            summary(d, cases, commit=C, dirty=False, suite=sub.capitalize())
            body = json.dumps({'suite': sub, 'cases': [{'id': 'MED-03.x', 'status': 'PASS'}]}) if att.endswith('.json') else 'test x ... ok\n'
            open(os.path.join(d, att), 'w').write(body)
            open(os.path.join(d, 'commands.txt'), 'w').write('x')
        manifest(os.path.join(r, 'v'))
        if drop:
            os.remove(os.path.join(r, 'v', drop))
        if damage:
            open(os.path.join(r, 'v', damage), 'a').write(' ')
        if extra_missing:
            os.remove(os.path.join(r, 'v', extra_missing))
        cases, used, ign = L.load_summaries(r, C, '100', '1')
        return cases

    cs = two_suites(os.path.join(td, 't4full'))
    check('t4_complete_keeps_pass', cs['MED-03.x']['status'] == 'PASS' and cs['TEST.core.x']['status'] == 'PASS', {k: v['status'] for k, v in cs.items()})
    cs = two_suites(os.path.join(td, 't4miss'), drop='media/media-cases.json')
    m = cs['MED-03.x']
    check('t4_required_missing_not_pass', m['status'] != 'PASS' and 'media-cases.json' in m.get('evidence_problem', '') and '缺失' in m['evidence_problem']
          and cs['TEST.core.x']['status'] == 'PASS', {'media': m['status'], 'why': m.get('evidence_problem'), 'core': cs['TEST.core.x']['status']})
    cs = two_suites(os.path.join(td, 't4bad'), damage='media/media-cases.json')
    m = cs['MED-03.x']
    check('t4_required_damaged_not_pass', m['status'] != 'PASS' and '校验' in m.get('evidence_problem', '') and cs['TEST.core.x']['status'] == 'PASS',
          {'media': m['status'], 'why': m.get('evidence_problem')})
    cs = two_suites(os.path.join(td, 't4unrel'), extra_missing='media/commands.txt')
    check('t4_unrelated_missing_keeps_others', cs['MED-03.x']['status'] == 'PASS' and cs['TEST.core.x']['status'] == 'PASS', {k: v['status'] for k, v in cs.items()})
    # 必需附件在清单里没有（摘要另外宣称引用它）
    r = os.path.join(td, 't4unlisted'); d = os.path.join(r, 'v')
    summary(d, [{'id': 'MED-03.y', 'status': 'PASS', 'evidence': 'media-cases.json'}], commit=C, dirty=False); manifest(d)
    open(os.path.join(d, 'media-cases.json'), 'w').write('{}')  # 清单之后才出现
    cs, _, _ = L.load_summaries(r, C, '100', '1')
    check('t4_unlisted_attachment_not_pass', cs['MED-03.y']['status'] != 'PASS', cs['MED-03.y'].get('evidence_problem'))
    # 整个生成器：缺件时退出码非零，但仍写出台账；完整时为 0
    for name, drop, want in [('t4_exit_complete', None, 0), ('t4_exit_missing', 'media/media-cases.json', 3)]:
        r = os.path.join(td, name)
        two_suites(r, drop=drop)
        o = os.path.join(td, name + '-out')
        p = subprocess.run([sys.executable, os.path.join(HERE, '..', 'ledger.py'), r, o, C, '100', '1'], capture_output=True)
        check(name, p.returncode == want and os.path.isfile(os.path.join(o, 'ledger.json')), {'code': p.returncode})

    # ---------------- U4：附件按精确路径与内容绑定（媒体、界面、性能、安装各有正反对照）
    def bound(r, sub, case, rel, body, place=None, also=None):
        d = os.path.join(r, 'v', sub)
        summary(d, [case], commit=C, dirty=False, suite=sub.capitalize())
        target = os.path.join(d, place or rel)
        os.makedirs(os.path.dirname(target), exist_ok=True)
        open(target, 'w', encoding='utf-8').write(body)
        if also:
            for rp, b in also:
                os.makedirs(os.path.dirname(os.path.join(d, rp)), exist_ok=True)
                open(os.path.join(d, rp), 'w', encoding='utf-8').write(b)
        manifest(os.path.join(r, 'v'))
        cs, _, _ = L.load_summaries(r, C, '100', '1')
        return cs[case['id']]
    med = {'id': 'MED-05.y', 'status': 'PASS', 'evidence': 'media-cases.json'}
    good = json.dumps({'suite': 'media', 'cases': [{'id': 'MED-05.y', 'status': 'PASS'}]})
    scen = [
        ('u4_media_ok', 'media', med, 'media-cases.json', good, None, None, True),
        ('u4_other_subdir', 'media', med, 'media-cases.json', good, 'archived/media-cases.json', None, False),
        ('u4_empty_cases', 'media', med, 'media-cases.json', json.dumps({'suite': 'media', 'cases': []}), None, None, False),
        ('u4_wrong_suite', 'media', med, 'media-cases.json', json.dumps({'suite': 'bench', 'cases': [{'id': 'MED-05.y', 'status': 'PASS'}]}), None, None, False),
        ('u4_missing_id', 'media', med, 'media-cases.json', json.dumps({'suite': 'media', 'cases': [{'id': 'MED-05.z', 'status': 'PASS'}]}), None, None, False),
        ('u4_duplicate_id', 'media', med, 'media-cases.json', json.dumps({'suite': 'media', 'cases': [{'id': 'MED-05.y', 'status': 'PASS'}] * 2}), None, None, False),
        ('u4_summary_pass_attachment_fail', 'media', med, 'media-cases.json', json.dumps({'suite': 'media', 'cases': [{'id': 'MED-05.y', 'status': 'FAIL'}]}), None, None, False),
        ('u4_ui_ok', 'ui', {'id': 'E2E.R1.x', 'status': 'PASS', 'evidence': 'e2e/e2e-results.json'}, 'e2e/e2e-results.json', json.dumps({'cases': [{'id': 'R1.x', 'status': 'PASS'}]}), None, None, True),
        ('u4_ui_flat_name_wrong_place', 'ui', {'id': 'E2E.R1.x', 'status': 'PASS', 'evidence': 'e2e-results.json'}, 'e2e-results.json', json.dumps({'cases': [{'id': 'R1.x', 'status': 'PASS'}]}), 'old/e2e-results.json', None, False),
        # 第六轮 V5：性能附件按采样协议重算，合格对照用与 bench.rs 同形的样本（旧对照只给 1 个点，已不足以支持通过）
        ('u4_perf_ok', 'bench', {'id': 'PERF-03.ci', 'status': 'PASS', 'evidence': 'bench-cases.json'}, 'bench-cases.json', json.dumps({'suite': 'bench', 'cases': [{'id': 'PERF-03.ci', 'status': 'PASS'}]}), None, [('perf02-memory.json', json.dumps(BPF[1])), ('play01-diag.json', json.dumps(BPF[0]))], True),
        ('u4_perf_one_point', 'bench', {'id': 'PERF-03.ci', 'status': 'PASS', 'evidence': 'bench-cases.json'}, 'bench-cases.json', json.dumps({'suite': 'bench', 'cases': [{'id': 'PERF-03.ci', 'status': 'PASS'}]}), None, [('perf02-memory.json', json.dumps(BPF[1][:1])), ('play01-diag.json', json.dumps(BPF[0]))], False),
        ('u4_perf_empty_samples', 'bench', {'id': 'PERF-03.ci', 'status': 'PASS', 'evidence': 'bench-cases.json'}, 'bench-cases.json', json.dumps({'suite': 'bench', 'cases': [{'id': 'PERF-03.ci', 'status': 'PASS'}]}), None, [('perf02-memory.json', '[]')], False),
        ('u4_pkg_ok', 'package', {'id': 'PERF-01.idle', 'status': 'PASS', 'evidence': 'perf01-idle.json'}, 'perf01-idle.json', json.dumps(BP.idle_fixture()), None, None, True),
        ('u4_pkg_two_points', 'package', {'id': 'PERF-01.idle', 'status': 'PASS', 'evidence': 'perf01-idle.json'}, 'perf01-idle.json', json.dumps(BP.idle_fixture(2)), None, None, False),
        ('u4_pkg_empty', 'package', {'id': 'PERF-01.idle', 'status': 'PASS', 'evidence': 'perf01-idle.json'}, 'perf01-idle.json', json.dumps({'samples': [], 'avg_mib': 60}), None, None, False),
        ('u4_log_test_missing', 'core', {'id': 'TEST.vm-core.a::b', 'status': 'PASS', 'evidence': 'core.test.log'}, 'core.test.log', 'test a::c ... ok\n', None, None, False),
        ('u4_empty_log_no_command', 'core', {'id': 'CORE.fmt', 'status': 'PASS', 'evidence': 'core.fmt.log'}, 'core.fmt.log', '', None, None, False),
        ('u4_empty_log_command_ok', 'core', {'id': 'CORE.fmt', 'status': 'PASS', 'evidence': 'core.fmt.log'}, 'core.fmt.log', '', None, [('commands.txt', 'core.fmt\tcargo fmt --check\texit=0\t1s\n')], True),
    ]
    for name, sub, case, rel, body, place, also, want in scen:
        c = bound(os.path.join(td, name), sub, case, rel, body, place, also)
        check(name, (c['status'] == 'PASS') == want, {'status': c['status'], 'why': c.get('evidence_problem')})

    # ---------------- T5：次数按单位分开、从结构化记录取
    r = os.path.join(td, 't5'); d = os.path.join(r, 'v')
    wins = [{'kind': 'recovery', 'round': k, 'valid': k != 2, 'mean_mib': 60.0 + k if k != 2 else None, 'cpu_pct': 0.05 if k != 2 else None,
             'samples': 61 if k != 2 else 0} for k in (1, 2, 3)] + [{'kind': 'stress', 'round': k, 'valid': True, 'peak_mib': 300.0 + k, 'samples': 90} for k in (1, 2, 3)]
    perf = {'id': 'PERF-02.ci', 'status': 'FAIL', 'actual': '第 2 轮恢复窗口缺失', 'evidence': 'perf02-memory.json', 'metrics': {
        'switches': {'unit': '次', 'planned': 300, 'received': 300, 'valid': 300, 'failed': 0, 'missing': 0},
        'cancels': {'unit': '次', 'planned': 15, 'received': 15, 'valid': 15, 'failed': 0, 'missing': 0},
        'recovery': {'unit': '轮', 'planned': 3, 'received': 2, 'valid': 2, 'failed': 0, 'missing': 1},
        'stress': {'unit': '轮', 'planned': 3, 'valid': 3, 'missing': 0}, 'windows': wins}}
    # 第六轮：48/50 是实测未达标（FAIL）；旧版本条为 PASS + 空附件，新规则下空附件不能支持通过
    q = {'id': 'BENCH.query_10k', 'status': 'FAIL', 'actual': '共 50 次（描述文字）', 'evidence': 'search10k.json',
         'metrics': {'unit': '次', 'planned': 50, 'received': 48, 'valid': 48, 'failed': 0, 'missing': 2}}
    summary(d, [perf, q], commit=C, dirty=False)
    for f in ('perf02-memory.json', 'search10k.json'):
        open(os.path.join(d, f), 'w').write('{}')
    manifest(d)
    o = os.path.join(td, 't5-out'); os.makedirs(o, exist_ok=True)
    cs, _, _ = L.load_summaries(r, C, '100', '1')
    L.bench(cs, r, C, '100', o, '1')
    rows = list(csv.DictReader(open(os.path.join(o, 'benchmarks.csv'), encoding='utf-8-sig')))
    rec = [x for x in rows if x['场景'] == '压力恢复' and x['版本'].startswith('Rust') and '均值' in x['指标'] and 'CPU' not in x['指标']][0]
    peak = [x for x in rows if x['场景'] == '压力恢复' and x['版本'].startswith('Rust') and '峰值' in x['指标']][0]
    qr = [x for x in rows if x['场景'] == '组合查询' and x['版本'].startswith('Rust')][0]
    check('t5_recovery_counts_in_rounds', (rec['实测总次数'], rec['缺失次数'], rec['计数单位']) == ('2', '1', '轮') and '第2轮 缺' in rec['中位数或汇总值'],
          {k: rec[k] for k in ('实测总次数', '缺失次数', '计数单位', '中位数或汇总值')})
    check('t5_peak_counts_in_rounds', (peak['实测总次数'], peak['计数单位']) == ('3', '轮') and '300' not in peak['实测总次数'], {k: peak[k] for k in ('实测总次数', '计数单位')})
    check('t5_no_315', all(x['实测总次数'] != '315' for x in rows) and '300/300' in rec['备注或缺测原因'] and '15/15' in rec['备注或缺测原因'], rec['备注或缺测原因'])
    check('t5_query_from_structured', (qr['实测总次数'], qr['缺失次数'], qr['计数来源']) == ('48', '2', 'BENCH.query_10k.metrics'), {k: qr[k] for k in ('实测总次数', '缺失次数', '计数来源')})

    # ---------------- 第七轮 W6：台账专属向量（bench-vectors.json 的 ledger_vectors）——附件、独立重算、摘要、最终 CSV 四处一致；
    # 合法场景清单（bench-scenario.json）对照轮转表、首帧、取消实例、查询序列与索引规模；证据矛盾判证据无效，完整数据超标判未达标。
    def w6_bundle(d, mutate, commit=C):
        play, mem = BP.good_fixture()
        sm = [1.0 + (i % 10) * 0.1 for i in range(50)]
        q = {'protocol': BP.PROTOCOL, 'n': 10000, 'queries': 50, 'samples_ms': sm, 'p50_ms': BP.pct(sm, 0.5), 'p95_ms': BP.pct(sm, 0.95),
             'n1000': {'n': 1000, 'queries': 50, 'samples_ms': [x / 10 for x in sm], 'p50_ms': BP.pct([x / 10 for x in sm], 0.5),
                       'p95_ms': BP.pct([x / 10 for x in sm], 0.95)}, 'query_sequence': list(BP.QUERY_SEQUENCE)}
        st = {'PERF-02.ci': 'PASS'}
        fix = {}
        # 摘要默认按变异前的数据生成（审核包 w6-bench.py 的做法：只改原始附件，摘要留旧值）；resummarize 时按变异后的数据重写摘要
        _, rp = BP.check_play(play)
        _, r2 = BP.check_perf02(play, mem, 4)
        _, rq = BP.check_search(q)
        mutate('data', play, mem, q, st, fix)
        if fix.get('resummarize'):
            _, r2 = BP.check_perf02(play, mem, 4)
        pm = {'unit': '次', 'planned': 50, 'received': rp['received'], 'ok': rp['ok'], 'failed': rp['failed'], 'missing': rp['missing'],
              'p50_ms': rp.get('p50_ms'), 'p95_ms': rp.get('p95_ms')}
        wins = [{'kind': 'recovery', 'round': x['round'], 'valid': x['valid'], 'mean_mib': x['mean_mib'], 'cpu_pct': x['cpu_pct']} for x in r2['recovery']]
        wins += [{'kind': 'stress', 'round': k, 'valid': True, 'peak_mib': 70.0} for k in (1, 2, 3)]
        m2 = {'switches': {'unit': '次', 'planned': 300, 'received': 300, 'valid': r2['switch_valid'], 'failed': 300 - r2['switch_valid'], 'missing': 0},
              'cancels': {'unit': '次', 'planned': 15, 'received': 15, 'valid': r2['cancel_valid'], 'failed': 15 - r2['cancel_valid'], 'missing': 0},
              'recovery': {'unit': '轮', 'planned': 3, 'received': 3, 'valid': 3, 'failed': 0, 'missing': 0},
              'stress': {'unit': '轮', 'planned': 3, 'valid': 3, 'missing': 0}, 'windows': wins, 'baseline_mib': r2['baseline_mib'], 'rounds': 3}
        bench_cases = [
            {'id': 'PLAY-01.diag', 'status': 'PASS', 'expected': '', 'evidence': 'bench-cases.json', 'kind': 'diagnostic', 'metrics': pm,
             'actual': f"计划 50，收到 {pm['received']}，正确 {pm['ok']}，失败 {pm['failed']}，缺失 {pm['missing']}，P50 {pm['p50_ms']:.1f} ms，P95 {pm['p95_ms']:.1f} ms"},
            {'id': 'PERF-02.ci', 'status': st['PERF-02.ci'], 'expected': '', 'actual': '见窗口', 'evidence': 'bench-cases.json', 'kind': 'automated-ci', 'metrics': m2},
            {'id': 'PERF-03.ci', 'status': 'PASS', 'expected': '', 'actual': '残留 0', 'evidence': 'bench-cases.json', 'kind': 'automated-ci'}]
        qcases = []
        for cid, key, blk in (('BENCH.query_10k', '10k', q), ('BENCH.query_1k', '1k', q['n1000'])):
            r_ = rq.get(key) or {}
            qcases.append({'id': cid, 'status': 'PASS', 'expected': '', 'evidence': 'search10k.json', 'kind': 'automated',
                           'actual': f"50 次，P50 {r_.get('p50_ms', 0):.2f} ms，P95 {r_.get('p95_ms', 0):.2f} ms",
                           'metrics': {'unit': '次', 'planned': 50, 'received': 50, 'valid': 50, 'failed': 0, 'missing': 0,
                                       'p50_ms': r_.get('p50_ms'), 'p95_ms': r_.get('p95_ms')}})
        summ = json.loads(json.dumps(bench_cases + qcases))
        mutate('summary', play, mem, q, st, {'cases': {c['id']: c for c in summ}})
        os.makedirs(d, exist_ok=True)
        summary(d, summ, commit=commit, dirty=False, suite='Bench', environment={'logical_processors': 4})
        for name, body in (('bench-cases.json', {'suite': 'bench', 'cases': bench_cases}), ('play01-diag.json', play), ('perf02-memory.json', mem),
                           ('search10k.json', q)):
            json.dump(body, open(os.path.join(d, name), 'w', encoding='utf-8'), ensure_ascii=False)
        manifest(d, commit=commit)

    def m_none(stage, play, mem, q, st, fix):
        pass

    def m_one_clip(stage, play, mem, q, st, fix):
        if stage == 'data':
            sw = play['perf02']['switches']
            for x in sw:
                for f in ('clip_id', 'opened', 'expect', 'got'):
                    x[f] = sw[0][f]

    def m_frame8(stage, play, mem, q, st, fix):
        if stage == 'data':
            for x in play['samples']:
                x['code']['frame'] = x['expect_frame'] = 8

    def m_cancel1(stage, play, mem, q, st, fix):
        if stage == 'data':
            for x in play['perf02']['cancels']:
                x['round'] = 1

    def m_512(stage, play, mem, q, st, fix, mode):
        if stage == 'data':
            mk = {x['name']: x['t'] for x in play['perf02']['marks']}
            fix['resummarize'] = mode != 'stale'
            for x in mem:
                if mk['round2_recovery_start'] <= x['t'] <= mk['round2_recovery_end']:
                    x['ws'] = 512 * 1048576
            if mode == 'fail':
                st['PERF-02.ci'] = 'FAIL'

    def m_query(stage, play, mem, q, st, fix, what):
        if stage == 'data':
            if what == 'fakes':
                q['query_sequence'] = ['dummy' + str(i % 5) for i in range(50)]
            elif what == 'sort':
                q['query_sequence'][0] = q['query_sequence'][0].rpartition('|')[0] + '|relevance'
            elif what == 'size':
                q['n'] = 5000

    def m_sum(stage, play, mem, q, st, fix, what):
        if stage == 'summary':
            if what == 'play_p95':
                fix['cases']['PLAY-01.diag']['metrics']['p95_ms'] = 4999.0
            elif what == 'play_text':
                c = fix['cases']['PLAY-01.diag']
                c['actual'] = c['actual'].rsplit('P95', 1)[0] + 'P95 4999.0 ms'
            elif what == 'query_p95':
                fix['cases']['BENCH.query_10k']['metrics']['p95_ms'] = 4999.0

    W6 = {
        'w6_ledger_control': m_none,
        'w6_ledger_switch_one_clip_300': m_one_clip,
        'w6_ledger_play_first_frame_8': m_frame8,
        'w6_ledger_cancels_all_round1': m_cancel1,
        'w6_ledger_recovery_512_summary_stale': lambda *a: m_512(*a, mode='stale'),
        'w6_ledger_recovery_512_real_fail': lambda *a: m_512(*a, mode='fail'),
        'w6_ledger_recovery_512_summary_pass': lambda *a: m_512(*a, mode='pass'),
        'w6_ledger_query_five_fakes': lambda *a: m_query(*a, what='fakes'),
        'w6_ledger_query_sort_changed': lambda *a: m_query(*a, what='sort'),
        'w6_ledger_query_index_size': lambda *a: m_query(*a, what='size'),
        'w6_ledger_play_summary_p95': lambda *a: m_sum(*a, what='play_p95'),
        'w6_ledger_play_actual_text_p95': lambda *a: m_sum(*a, what='play_text'),
        'w6_ledger_query_summary_p95': lambda *a: m_sum(*a, what='query_p95'),
    }
    for v in BP.VECTORS['ledger_vectors']:
        name = v['name']
        r = os.path.join(td, name)
        w6_bundle(os.path.join(r, 'v'), W6[name])
        o = os.path.join(td, name + '-out')
        pr = subprocess.run([sys.executable, os.path.join(HERE, '..', 'ledger.py'), r, o, C, '100', '1'], capture_output=True)
        rows = list(csv.DictReader(open(os.path.join(o, 'benchmarks.csv'), encoding='utf-8-sig')))
        info = json.load(open(os.path.join(o, 'ledger.json'), encoding='utf-8'))
        rr = [x for x in rows if x['版本'].startswith('Rust') and (x['场景'] in ('压力恢复', '组合查询') or (x['场景'] == '切换视频' and 'H.264' in x['样本']))]
        verdicts = {f"{x['场景']}/{x['指标']}": x['判定'] for x in rr}
        why = '；'.join(p['problem'] for p in info['evidence_problems'])
        if v['expect'] == 'PASS':
            ok = pr.returncode == 0 and not why and all('达标' in x and '未达标' not in x for x in verdicts.values()) and len(verdicts) == 5
        elif v['expect'] == '未达标':
            ok = (pr.returncode == 0 and not why and all('未达标' in verdicts[k] for k in verdicts if k.startswith('压力恢复'))
                  and sum(k.startswith('压力恢复') for k in verdicts) == 3)
        else:
            ok = pr.returncode == 3 and v['reason'] in why and any('证据无效' in x for x in verdicts.values())
        check(name, ok, {'exit': pr.returncode, 'verdicts': verdicts, 'why': why[:160]})

    # ---------------- 第七轮 W6 残余：按受测提交强制协议 2。删掉 protocol 字段不能再绕过切换帧号检查；
    # 早于协议 2 的历史提交（BP.PRE_PROTOCOL2_COMMITS）仍按原规则容忍缺字段，保证历史运行可逐字节重算。
    LEGACY = '99cb3e9aeed7c61c273b6c1f9bab89b9c0ed802e'
    assert LEGACY in BP.PRE_PROTOCOL2_COMMITS and not BP.protocol_required(LEGACY) and BP.protocol_required(C)

    def m_drop_protocol(stage, play, mem, q, st, fix, frame=None, search=True):
        if stage == 'data':
            play.pop('protocol', None)
            if search:
                q.pop('protocol', None)
            if frame is not None:
                for x in play['perf02']['switches']:
                    x['frame'] = frame

    W7 = [
        # 名称, 变异, 受测提交, 期望（'invalid' = 退出 3 且原因含「未声明协议」；'pass' = 退出 0 且五行达标）
        ('w7_protocol_dropped_switch_frame8_new_commit', lambda *a: m_drop_protocol(*a, frame=8), C, 'invalid'),
        ('w7_protocol_dropped_only_new_commit', m_drop_protocol, C, 'invalid'),
        ('w7_search_protocol_dropped_new_commit', lambda *a: a[3].pop('protocol', None) if a[0] == 'data' else None, C, 'invalid'),
        ('w7_protocol_dropped_legacy_commit_control', m_drop_protocol, LEGACY, 'pass'),
        ('w7_protocol_declared_new_commit_control', m_none, C, 'pass'),
    ]
    for name, mut, commit, want in W7:
        r = os.path.join(td, name)
        w6_bundle(os.path.join(r, 'v'), mut, commit=commit)
        o = os.path.join(td, name + '-out')
        pr = subprocess.run([sys.executable, os.path.join(HERE, '..', 'ledger.py'), r, o, commit, '100', '1'], capture_output=True)
        rows = list(csv.DictReader(open(os.path.join(o, 'benchmarks.csv'), encoding='utf-8-sig')))
        info = json.load(open(os.path.join(o, 'ledger.json'), encoding='utf-8'))
        rr = [x for x in rows if x['版本'].startswith('Rust') and (x['场景'] in ('压力恢复', '组合查询') or (x['场景'] == '切换视频' and 'H.264' in x['样本']))]
        verdicts = {f"{x['场景']}/{x['指标']}": x['判定'] for x in rr}
        why = '；'.join(p['problem'] for p in info['evidence_problems'])
        if want == 'pass':
            ok = pr.returncode == 0 and not why and len(verdicts) == 5 and all('达标' in x and '未达标' not in x for x in verdicts.values())
        else:
            ok = pr.returncode == 3 and '未声明协议' in why and any('证据无效' in x for x in verdicts.values())
            if name.startswith('w7_search'):
                ok = ok and '证据无效' in verdicts.get('组合查询/提交至可见', '') and '检索附件' in why
            else:
                ok = ok and '证据无效' in verdicts.get('切换视频/点击至正确首帧', '') and all('证据无效' in v for k, v in verdicts.items() if k.startswith('压力恢复'))
        check(name, ok, {'exit': pr.returncode, 'verdicts': verdicts, 'why': why[:200]})

fail = [r for r in results if r['status'] != 'PASS']
for r in results:
    print(f"[{r['status']}] LEDGER.{r['case']}: {json.dumps(r['actual'], ensure_ascii=False)[:200]}")
print(f'台账自检：{len(results) - len(fail)}/{len(results)} 通过')
if len(sys.argv) > 1:
    json.dump(results, open(sys.argv[1], 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
sys.exit(1 if fail else 0)
