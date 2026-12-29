#!/usr/bin/env python3
"""从一次 CI 运行（或本机 verify.ps1 运行）的原始 summary.json 生成验收台账与性能记录。

用法：python3 docs/rewrite/ledger.py <结果根目录> <输出目录> <构建提交（40 位）> [CI 运行号] [重试次数] [--generator <生成器提交>]

规则（不手填 PASS，不按固定编号回填）：
  * 证据来源：只读取 evidence-manifest.json（CI 各作业生成，绑定提交号、运行号、重试次数、平台、作业与文件校验值）里
    列出且 SHA-256 一致的文件；不在清单里的文件、校验值不符、清单提交/运行号/重试次数不符、同一作业的重复清单一律不采信。
  * 每个 VM 编号在 ledger-map.json 里列出必过子项（具体的 case_id / 测试名）、场景、设备和证据。
  * summary.json 必须显式写明 commit（等于构建提交）且 dirty 为 false；缺字段即不采信。
  * 媒体耗时、安装体积、新旧对照只从已验证清单里读，不全目录搜集、不取第一个匹配。
  * 次数取 case 的结构化 metrics（计划/收到/成功/失败/缺失）；没有结构化数据时写「未知」，不从文字里猜。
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


import hashlib


def _sha256(p):
    h = hashlib.sha256()
    with open(p, 'rb') as f:
        for blk in iter(lambda: f.read(1 << 20), b''):
            h.update(blk)
    return h.hexdigest()


def load_manifests(root, commit, run_id=None, attempt=None):
    """返回 (已验证文件的绝对路径 → 元数据, 采用的清单, 忽略原因)。"""
    verified, used, ignored, seen = {}, [], [], {}
    for mp in sorted(glob.glob(os.path.join(root, '**', 'evidence-manifest.json'), recursive=True)):
        rel = os.path.relpath(mp, root)
        try:
            m = json.load(open(mp, encoding='utf-8-sig'))
        except Exception as e:  # noqa: BLE001
            ignored.append((rel, f'清单无法解析：{e}'))
            continue
        if not commit or m.get('commit') != commit:
            ignored.append((rel, f"清单提交 {m.get('commit')} 与构建提交不符"))
            continue
        if run_id and str(m.get('run_id')) != str(run_id):
            ignored.append((rel, f"清单来自运行 {m.get('run_id')}，不是 {run_id}"))
            continue
        if attempt and str(m.get('run_attempt')) != str(attempt):
            ignored.append((rel, f"清单来自第 {m.get('run_attempt')} 次重试，不是第 {attempt} 次"))
            continue
        key = (str(m.get('run_id')), str(m.get('run_attempt')), m.get('job'), m.get('platform'))
        if key in seen:
            ignored.append((rel, f'与 {seen[key]} 是同一作业的重复清单'))
            continue
        seen[key] = rel
        base = os.path.dirname(mp)
        paths = [f.get('path') for f in m.get('files', [])]
        dup = {p for p in paths if paths.count(p) > 1}
        bad = 0
        for f in m.get('files', []):
            if f.get('path') in dup:
                ignored.append((os.path.join(os.path.dirname(rel), f['path']), '清单内重复列出'))
                bad += 1
                continue
            p = os.path.normpath(os.path.join(base, f['path']))
            if not p.startswith(os.path.normpath(base) + os.sep):
                ignored.append((f['path'], '路径越出清单目录'))
                bad += 1
                continue
            if not os.path.isfile(p):
                ignored.append((os.path.relpath(p, root), '清单列出但文件缺失'))
                bad += 1
                continue
            if _sha256(p) != f.get('sha256'):
                ignored.append((os.path.relpath(p, root), '校验值与清单不符'))
                bad += 1
                continue
            verified[os.path.abspath(p)] = dict(f, manifest=rel, job=m.get('job'), platform=m.get('platform'),
                                                run_id=m.get('run_id'), run_attempt=m.get('run_attempt'))
        used.append(f"{rel}（{m.get('job')}/{m.get('platform')}，run {m.get('run_id')}#{m.get('run_attempt')}，{len(m.get('files', [])) - bad} 个文件）")
    return verified, used, ignored


def load_summaries(root, commit, run_id=None, attempt=None, verified=None):
    if verified is None:
        verified, _, mignored = load_manifests(root, commit, run_id, attempt)
    else:
        mignored = []
    cases, used, ignored = {}, [], list(mignored)
    for p in sorted(glob.glob(os.path.join(root, '**', 'summary.json'), recursive=True)):
        rel = os.path.relpath(p, root)
        if os.path.abspath(p) not in verified:
            ignored.append((rel, '不在任何已验证的证据清单里'))
            continue
        try:
            with open(p, encoding='utf-8-sig') as f:
                s = json.load(f)
        except Exception as e:  # noqa: BLE001
            ignored.append((p, f'无法解析：{e}'))
            continue
        if s.get('inject'):
            ignored.append((rel, f"失败注入运行（{s['inject']}），不作为验收证据"))
            continue
        if s.get('synthetic'):
            ignored.append((rel, '合成输入（判定自检），不作为验收证据'))
            continue
        if 'commit' not in s or not s.get('commit'):
            ignored.append((rel, '缺少提交号'))
            continue
        if s['commit'] != commit:
            ignored.append((rel, f"提交 {s.get('commit')} 与构建提交不符"))
            continue
        if s.get('dirty') is not False:
            ignored.append((rel, '工作区状态未知（缺 dirty）' if 'dirty' not in s or s.get('dirty') is None else '工作区有未提交改动'))
            continue
        used.append(rel)
        for c in s.get('cases', []):
            cid = c['id']
            prev = cases.get(cid)
            # 同一 case 多次出现：FAIL 优先，其次 BLOCKED/NOT_RUN，最后 PASS（不挑好的结果）
            rank = {'FAIL': 3, 'BLOCKED': 2, 'NOT_RUN': 1, 'PASS': 0}
            if prev is None or rank.get(c['status'], 1) > rank.get(prev['status'], 1):
                cases[cid] = dict(c, run=rel, run_dir=os.path.dirname(os.path.abspath(p)))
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


def bench(cases, root, commit, run_id, out, attempt=None, verified=None):
    """50 条性能记录：模板沿用 docs/rewrite/benchmarks.csv 的场景与口径，测量列全部重新生成。
    只读已验证清单里的文件；媒体耗时只取与已采信 summary 同目录、Windows 平台的 media-cases.json。"""
    with open(os.path.join(HERE, 'benchmarks.csv'), encoding='utf-8-sig') as f:
        tmpl = list(csv.DictReader(f))
    if verified is None:
        verified, _, _ = load_manifests(root, commit, run_id, attempt)
    accepted_dirs = {c.get('run_dir') for c in cases.values() if c.get('run_dir')}
    timings = []
    for p, meta in sorted(verified.items()):
        if os.path.basename(p) != 'media-cases.json' or meta.get('platform') != 'windows':
            continue
        if os.path.dirname(p) not in accepted_dirs:
            continue
        try:
            timings += json.load(open(p, encoding='utf-8-sig'))['environment'].get('export_timings', [])
        except Exception:  # noqa: BLE001
            pass
    sizes_files = [p for p, meta in sorted(verified.items()) if os.path.basename(p) == 'sizes.txt' and meta.get('job') == 'compare']
    cmp_dir = sizes_files[0] if len(sizes_files) == 1 else None
    sizes, perf = {}, {}
    if cmp_dir:
        for line in open(cmp_dir, encoding='utf-8-sig'):
            k, _, v = line.strip().rpartition(' ')
            sizes[k] = int(v) if v.isdigit() else v
        for lab in ('old', 'new'):
            q = os.path.join(os.path.dirname(cmp_dir), f'perf-{lab}.json')
            if os.path.abspath(q) in verified:
                perf[lab] = json.load(open(q, encoding='utf-8-sig'))
    env = f'GitHub windows-latest（无 GPU） run {run_id or "本机"} / {commit[:8]}'

    def tm(prefix):
        v = [t['millis'] for t in timings if t['name'].startswith(prefix)]
        return v

    def case_val(cid):
        c = cases.get(cid)
        return (c['actual'], c['status'], c['run']) if c else (None, None, None)

    def counts(cid):
        """结构化次数：(收到, 失败, 缺失)；没有 metrics → 全部「未知」。"""
        m = (cases.get(cid) or {}).get('metrics')
        if not isinstance(m, dict) or not all(k in m for k in ('received', 'failed', 'missing')):
            return '未知', '未知', '未知'
        return str(m['received']), str(m['failed']), str(m['missing'])

    out_rows = []
    for r in tmpl:
        row = dict(r)
        for k in ('构建标识', 'CPU / GPU / 磁盘', '系统 / 驱动 / WebView2', '实测总次数', '失败次数', '缺失次数', '中位数或汇总值', 'P95', '原始记录位置', '备注或缺测原因'):
            row[k] = ''
        cnt = None  # 结构化次数（收到, 失败, 缺失）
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
                cnt = counts('BENCH.query_10k')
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
                val, n, src = f'中位数 {statistics.median(v):.0f} ms（{len(v)} 次：{"/".join(str(x) for x in v)}）', len(v), 'media-cases.json'
                verdict = f'样本不足（{len(v)}/{want}）' if len(v) < int(want or 1) else '样本足够（无旧版同机对照，不能判 105%）'
        elif scen == '模板集锦' and new:
            v = tm('击杀速剪 18 秒')
            if v:
                val, n, src = f'中位数 {statistics.median(v):.0f} ms（{len(v)} 次：{"/".join(str(x) for x in v)}）', len(v), 'media-cases.json'
                verdict = f'样本不足（{len(v)}/{want}）' if len(v) < int(want or 1) else '样本足够（无旧版同机对照，不能判 105%）'
        elif scen == '进程退出' and new:
            a, s, src = case_val('PERF-03.exit_residue_ci')
            if a:
                val, n, verdict = a, 1, ('达标' if s == 'PASS' else '未达标')
        elif scen == '压力恢复' and new:
            a, s, src = case_val('PERF-02.ci')
            if a:
                val, n, verdict = a, 3, ('达标' if s == 'PASS' else '未达标（见 PERF-02.ci 问题）')
                cnt = counts('PERF-02.ci')
        elif scen == '切换视频' and new and 'H.264' in r['样本']:
            a, s, src = case_val('PLAY-01.diag')
            if a:
                val, n, verdict, note = a, 50, ('诊断达标' if s == 'PASS' else '诊断未达标'), '帧回调计时（诊断），不是可见正确画面计时；正式 PLAY-01 需录屏'
                cnt = counts('PLAY-01.diag')
        if verdict == 'NOT_RUN' and not note:
            note = '旧版无自动化入口，需在隔离真机/虚拟机人工测' if not new else '需要真机、冻结库、GPU 或尚未自动化'
        if cnt is not None:
            total, failed, missing = cnt
        elif n:
            # 单次读数（体积、计时列表）：只记录成功的读数，失败与缺失无结构化来源
            total, failed, missing = str(n), ('0' if scen in ('安装', '静置', '进程退出') else '未知'), ('0' if scen in ('安装', '静置', '进程退出') else '未知')
        else:
            total, failed, missing = 'NOT_RUN', '', ''
        row.update({'构建标识': env if verdict != 'NOT_RUN' else '', '实测总次数': total, '失败次数': failed, '缺失次数': missing,
                    '中位数或汇总值': val, '原始记录位置': src or '', '备注或缺测原因': note, '判定': verdict})
        out_rows.append(row)
    fields = [k for k in tmpl[0].keys() if k != '缺失次数']
    fields.insert(fields.index('失败次数') + 1, '缺失次数')
    fields += [k for k in out_rows[0].keys() if k not in fields]
    with open(os.path.join(out, 'benchmarks.csv'), 'w', encoding='utf-8-sig', newline='') as f:
        w = csv.DictWriter(f, fieldnames=fields)
        w.writeheader()
        w.writerows(out_rows)
    return len(out_rows)


def main():
    argv = list(sys.argv[1:])
    gen = ''
    if '--generator' in argv:
        i = argv.index('--generator')
        gen = argv[i + 1]
        del argv[i:i + 2]
    root, out = argv[0], argv[1]
    commit = argv[2] if len(argv) > 2 else ''
    run_id = argv[3] if len(argv) > 3 else ''
    attempt = argv[4] if len(argv) > 4 else ''
    if len(commit) != 40:
        sys.exit('构建提交必须是完整的 40 位提交号')
    os.makedirs(out, exist_ok=True)
    verified, manifests, mignored = load_manifests(root, commit, run_id, attempt)
    cases, used, ignored = load_summaries(root, commit, run_id, attempt, verified=verified)
    counts = acceptance(cases, commit, run_id, out)
    nb = bench(cases, root, commit, run_id, out, attempt, verified=verified)
    info = {'commit': commit, 'ci_run': run_id, 'run_attempt': attempt, 'generator_commit': gen or '未提供',
            'manifests_used': manifests, 'verified_files': len(verified), 'summaries_used': used, 'ignored': mignored + ignored,
            'case_count': len(cases), 'acceptance_counts': counts, 'benchmark_rows': nb}
    with open(os.path.join(out, 'ledger.json'), 'w', encoding='utf-8') as f:
        json.dump(info, f, ensure_ascii=False, indent=1)
    print(json.dumps(info, ensure_ascii=False, indent=1))


if __name__ == '__main__':
    main()
