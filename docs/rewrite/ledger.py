#!/usr/bin/env python3
"""从一次 CI 运行（或本机 verify.ps1 运行）的原始 summary.json 生成验收台账与性能记录。

用法：python3 docs/rewrite/ledger.py <结果根目录> <输出目录> <构建提交> [CI 运行号]

规则（不手填 PASS，不按固定编号回填）：
  * 每个 VM 编号在 ledger-map.json 里列出必过子项（具体的 case_id / 测试名）、场景、设备和证据。
  * 只采信 commit 与构建提交一致、且 dirty=false 的 summary.json；版本不符的结果忽略并记录。
  * 任一必过子项 FAIL → FAIL；任一缺失、BLOCKED、NOT_RUN → NOT_RUN（环境阻塞写 BLOCKED）；
  * 需要人工或真机证据的项（manual）即使自动部分全过也只能是 NOT_RUN，原因写明还缺什么；
  * 受环境硬限制的项（blocked）写 BLOCKED；后置增强项写 DEFERRED；
  * 只有全部必过子项 PASS、且不需要人工证据时才写 PASS。
"""
import csv
import glob
import json
import os
import statistics
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
OLD_DIR = 'C:' + chr(92) + 'vmold'


def load_summaries(root, commit):
    cases, used, ignored = {}, [], []
    for p in sorted(glob.glob(os.path.join(root, '**', 'summary.json'), recursive=True)):
        try:
            with open(p, encoding='utf-8-sig') as f:
                s = json.load(f)
        except Exception as e:  # noqa: BLE001
            ignored.append((p, f'无法解析：{e}'))
            continue
        rel = os.path.relpath(p, root)
        if s.get('inject'):
            ignored.append((rel, f"失败注入运行（{s['inject']}），不作为验收证据"))
            continue
        if s.get('synthetic'):
            ignored.append((rel, '合成输入（判定自检），不作为验收证据'))
            continue
        if commit and s.get('commit') and s['commit'] != commit:
            ignored.append((rel, f"提交 {s.get('commit')} 与构建提交不符"))
            continue
        if s.get('dirty'):
            ignored.append((rel, '工作区有未提交改动'))
            continue
        used.append(rel)
        for c in s.get('cases', []):
            cid = c['id']
            prev = cases.get(cid)
            # 同一 case 多次出现：FAIL 优先，其次 BLOCKED/NOT_RUN，最后 PASS（不挑好的结果）
            rank = {'FAIL': 3, 'BLOCKED': 2, 'NOT_RUN': 1, 'PASS': 0}
            if prev is None or rank.get(c['status'], 1) > rank.get(prev['status'], 1):
                cases[cid] = dict(c, run=rel)
    return cases, used, ignored


def judge(item, cases):
    if item.get('deferred'):
        return 'DEFERRED', [], 'V2.1 后续增强阶段，本轮不计成功或失败'
    req = item.get('required', [])
    rows, fails, missing = [], [], []
    for r in req:
        c = cases.get(r)
        if c is None:
            missing.append(r)
            rows.append(f'{r}=缺失')
        else:
            rows.append(f"{r}={c['status']}")
            if c['status'] == 'FAIL':
                fails.append(r)
            elif c['status'] != 'PASS':
                missing.append(r)
    if fails:
        return 'FAIL', rows, '失败子项：' + '、'.join(fails)
    if item.get('blocked'):
        return 'BLOCKED', rows, item['blocked'] + ('；另缺：' + '、'.join(missing) if missing else '')
    if missing:
        env = any(cases.get(m, {}).get('status') == 'BLOCKED' for m in missing)
        return ('BLOCKED' if env else 'NOT_RUN'), rows, '缺少或未通过：' + '、'.join(missing)
    if item.get('manual'):
        return 'NOT_RUN', rows, ('自动部分全部通过；' if req else '') + '仍需人工/真机：' + item['manual']
    if not req:
        return 'NOT_RUN', rows, '没有自动化子项'
    return 'PASS', rows, ''


def acceptance(cases, commit, run_id, out):
    with open(os.path.join(HERE, 'ledger-map.json'), encoding='utf-8') as f:
        mp = json.load(f)
    base = {}
    with open(os.path.join(HERE, 'acceptance.csv'), encoding='utf-8-sig') as f:
        for r in csv.DictReader(f):
            base[r['编号']] = r
    rows, counts = [], {}
    for vid, item in mp.items():
        st, sub, why = judge(item, cases)
        counts[st] = counts.get(st, 0) + 1
        b = base.get(vid, {})
        ev = sorted({cases[r]['run'] for r in item.get('required', []) if r in cases})
        npass = sum(1 for r in item.get('required', []) if cases.get(r, {}).get('status') == 'PASS')
        rows.append({
            '编号': vid, '阶段': b.get('阶段', ''), '优先级': b.get('优先级', ''), '任务': b.get('任务', ''), '通过条件': b.get('通过条件', ''),
            '状态': st, '必过子项（case_id=结果）': '；'.join(sub), '通过/必过': f"{npass}/{len(item.get('required', []))}",
            '场景': item.get('scenario', ''), '设备': item.get('device', ''), '提交号': commit, 'CI 运行': run_id or '',
            '证据（summary.json 所在运行）': '；'.join(ev + ([item['evidence']] if item.get('evidence') else [])),
            '缺测或失败原因': why,
        })
    with open(os.path.join(out, 'acceptance.csv'), 'w', encoding='utf-8-sig', newline='') as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    return counts


def bench(cases, root, commit, run_id, out):
    """50 条性能记录：模板沿用 docs/rewrite/benchmarks.csv 的场景与口径，测量列全部重新生成。"""
    with open(os.path.join(HERE, 'benchmarks.csv'), encoding='utf-8-sig') as f:
        tmpl = list(csv.DictReader(f))
    timings = []
    for p in glob.glob(os.path.join(root, '**', 'media-cases.json'), recursive=True):
        if 'linux' in p.replace('\\', '/'):
            continue
        try:
            timings += json.load(open(p, encoding='utf-8-sig'))['environment'].get('export_timings', [])
        except Exception:  # noqa: BLE001
            pass
    cmp_dir = next(iter(glob.glob(os.path.join(root, '**', 'sizes.txt'), recursive=True)), None)
    sizes, perf = {}, {}
    if cmp_dir:
        for line in open(cmp_dir, encoding='utf-8-sig'):
            k, _, v = line.strip().rpartition(' ')
            sizes[k] = int(v) if v.isdigit() else v
        for lab in ('old', 'new'):
            q = os.path.join(os.path.dirname(cmp_dir), f'perf-{lab}.json')
            if os.path.exists(q):
                perf[lab] = json.load(open(q, encoding='utf-8-sig'))
    env = f'GitHub windows-latest（无 GPU） run {run_id or "本机"} / {commit[:8]}'

    def tm(prefix):
        v = [t['millis'] for t in timings if t['name'].startswith(prefix)]
        return v

    def case_val(cid):
        c = cases.get(cid)
        return (c['actual'], c['status'], c['run']) if c else (None, None, None)

    out_rows = []
    for r in tmpl:
        row = dict(r)
        for k in ('构建标识', 'CPU / GPU / 磁盘', '系统 / 驱动 / WebView2', '实测总次数', '失败次数', '中位数或汇总值', 'P95', '原始记录位置', '备注或缺测原因'):
            row[k] = ''
        scen, metric, ver, want = r['场景'], r['指标'], r['版本'], r['建议次数']
        new = ver.startswith('Rust')
        verdict, val, n, src, note = 'NOT_RUN', '', 0, '', ''
        if scen == '安装' and metric == '压缩安装包大小':
            key = 'installer_new' if new else 'installer_old'
            if new and case_val('PKG.installer_size')[0]:
                val, n, src, verdict = case_val('PKG.installer_size')[0], 1, case_val('PKG.installer_size')[2], '已记录'
            elif key in sizes:
                val, n, src, verdict = f"{sizes[key]} 字节 = {sizes[key] / 1048576:.2f} MiB", 1, 'compare/sizes.txt', '已记录'
        elif scen == '安装' and metric == '基础安装目录':
            if new and case_val('PKG.install_dir')[0]:
                a, s, src = case_val('PKG.install_dir')
                val, n, verdict = a, 1, ('达标' if s == 'PASS' else '未达标')
            elif not new and OLD_DIR in sizes:
                b = sizes[OLD_DIR]
                val, n, src, verdict = f"{b} 字节 = {b / 1048576:.2f} MiB", 1, 'compare/sizes.txt', '已记录'
        elif scen == '静置' and new:
            a, s, src = case_val('PERF-01.idle_ci')
            if a:
                val, n, verdict, note = a, 1, ('达标（空库）' if s == 'PASS' else '未达标'), '空库静置，不代表 185 条冻结库口径'
        elif scen == '静置' and not new and 'old' in perf:
            p = perf['old']
            val = f"CPU {p['idle_cpu_pct']}%" if 'CPU' in metric else f"{p['idle_ws_private_avg_mib']} MiB"
            n, src, verdict, note = 1, 'compare/perf-old.json', '已记录', '空库，CI 隔离虚拟机'
        elif scen == '组合查询' and new:
            a, s, src = case_val('BENCH.query_10k')
            if a:
                val, n, verdict, note = a, 50, ('检索层达标' if s == 'PASS' else '未达标'), '检索层耗时，不含 IPC 与界面渲染（不等于「提交至可见」）'
        elif scen == '单片物理拉伸' and new:
            pref = '单片拉伸 a' if '960' in r['样本'] else '单片拉伸 b'
            v = tm(pref)
            if v:
                val, n, src = f'中位数 {statistics.median(v):.0f} ms（libx264，含成片校验）', len(v), 'media-cases.json'
                verdict = '样本足够（无旧版对照，不能判 105%）' if len(v) >= int(want or 1) else f'样本不足（{len(v)}/{want}）'
        elif scen == '三段手动集锦' and new:
            v = tm('手动 30 秒')
            if v:
                val, n, src, verdict = f'{v[0]} ms', len(v), 'media-cases.json', f'样本不足（{len(v)}/{want}）' if len(v) < int(want or 1) else '已记录'
        elif scen == '模板集锦' and new:
            v = tm('击杀速剪 18 秒')
            if v:
                val, n, src, verdict = f'{v[0]} ms', len(v), 'media-cases.json', f'样本不足（{len(v)}/{want}）' if len(v) < int(want or 1) else '已记录'
        elif scen == '进程退出' and new:
            a, s, src = case_val('PERF-03.exit_residue_ci')
            if a:
                val, n, verdict = a, 1, ('达标' if s == 'PASS' else '未达标')
        elif scen == '压力恢复' and new:
            a, s, src = case_val('PERF-02.ci')
            if a:
                val, n, verdict = a, 3, ('达标' if s == 'PASS' else '未达标（见 PERF-02.ci 问题）')
        elif scen == '切换视频' and new and 'H.264' in r['样本']:
            a, s, src = case_val('PLAY-01.diag')
            if a:
                val, n, verdict, note = a, 50, ('诊断达标' if s == 'PASS' else '诊断未达标'), '帧回调计时（诊断），不是可见正确画面计时；正式 PLAY-01 需录屏'
        if verdict == 'NOT_RUN' and not note:
            note = '旧版无自动化入口，需在隔离真机/虚拟机人工测' if not new else '需要真机、冻结库、GPU 或尚未自动化'
        row.update({'构建标识': env if verdict != 'NOT_RUN' else '', '实测总次数': str(n) if n else 'NOT_RUN', '失败次数': '0' if n else '',
                    '中位数或汇总值': val, '原始记录位置': src or '', '备注或缺测原因': note, '判定': verdict})
        out_rows.append(row)
    with open(os.path.join(out, 'benchmarks.csv'), 'w', encoding='utf-8-sig', newline='') as f:
        w = csv.DictWriter(f, fieldnames=list(out_rows[0].keys()))
        w.writeheader()
        w.writerows(out_rows)
    return len(out_rows)


def main():
    root, out = sys.argv[1], sys.argv[2]
    commit = sys.argv[3] if len(sys.argv) > 3 else ''
    run_id = sys.argv[4] if len(sys.argv) > 4 else ''
    os.makedirs(out, exist_ok=True)
    cases, used, ignored = load_summaries(root, commit)
    counts = acceptance(cases, commit, run_id, out)
    nb = bench(cases, root, commit, run_id, out)
    info = {'commit': commit, 'ci_run': run_id, 'summaries_used': used, 'ignored': ignored, 'case_count': len(cases),
            'acceptance_counts': counts, 'benchmark_rows': nb}
    with open(os.path.join(out, 'ledger.json'), 'w', encoding='utf-8') as f:
        json.dump(info, f, ensure_ascii=False, indent=1)
    print(json.dumps(info, ensure_ascii=False, indent=1))


if __name__ == '__main__':
    main()
