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
import re
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), 'tools'))
import bench_protocol as BP  # noqa: E402
import statistics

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


def bad_files(root, mignored):
    """清单校验中出问题的文件（缺失、校验失败等）：绝对路径 → 原因"""
    out = {}
    for rel, why in mignored:
        if why in PROBLEM_REASONS:
            out[os.path.abspath(os.path.join(root, rel))] = why
    return out


# 每个用例的必需附件：相对其 summary.json 所在目录的**精确路径**（不按文件名在子目录或兄弟目录里查找）。
# 默认：用例自己的 evidence 字段是 .json/.log/.txt 时即为必需附件（verify.ps1 写入相对运行目录的路径）；
# 另按用例前缀补充。合法的嵌套路径在这里显式列出。
EXTRA_DEPS = [
    ('PLAY-01.diag', ['play01-diag.json']),
    ('PERF-02.', ['perf02-memory.json']),
    ('PERF-03.ci', ['perf02-memory.json']),
]
# 旧版 verify.ps1 只写文件名、而文件实际在子目录里的：显式映射（不做模糊查找）
LEGACY_NESTED = {('E2E.', 'e2e-results.json'): 'e2e/e2e-results.json'}
PROBLEM_REASONS = ('清单列出但文件缺失', '校验值与清单不符', '清单内重复列出', '路径越出清单目录')


def _safe_rel(rel):
    rel = rel.replace('\\', '/').strip()
    n = os.path.normpath(rel)
    if os.path.isabs(rel) or n.startswith('..') or n == '.':
        return None
    return n


def case_deps(c):
    deps = []
    e = (c.get('evidence') or '').strip()
    if e and os.path.splitext(e)[1].lower() in ('.json', '.log', '.txt'):
        for (pre, name), nested in LEGACY_NESTED.items():
            if c['id'].startswith(pre) and e == name:
                e = nested
        deps.append((e, True))
    for pre, extra in EXTRA_DEPS:
        if c['id'].startswith(pre):
            deps += [(x, False) for x in extra if x not in [d for d, _ in deps]]
    return deps


def raw_id(cid, dep):
    """附件里对应这条用例的原始编号"""
    if os.path.basename(dep) == 'e2e-results.json' and cid.startswith('E2E.'):
        return cid[4:]
    return cid


_VERIFIED_REF = {}


def commands_ok(run_dir, step):
    f = os.path.join(run_dir, 'commands.txt')
    if os.path.abspath(f) not in _VERIFIED_REF.get('v', {}):
        return False
    try:
        lines = open(f, encoding='utf-8-sig', errors='replace').read().splitlines()
    except OSError:
        return False
    hits = [ln.split('\t') for ln in lines if ln.split('\t')[0].replace('.', '_') == step.replace('.', '_')]
    return len(hits) == 1 and len(hits[0]) >= 3 and hits[0][2].strip() == 'exit=0'


def validate_attachment(path, cid, dep, summary, case, own=True):
    """附件内容结构与本用例的一致性。返回问题描述或 None。"""
    try:
        raw = open(path, 'rb').read()
    except OSError as e:
        return f'读不了：{e}'
    name = os.path.basename(dep)
    if not raw.strip():
        # 没有输出的成功命令（例如 cargo fmt --check）：只认同一运行、已验证的 commands.txt 里这一步 exit=0 的记录
        if name.endswith('.log') and commands_ok(os.path.dirname(path), name[:-4]):
            return None
        return '内容为空'
    if name.endswith('.log') or name.endswith('.txt'):
        if cid.startswith('TEST.') and name.endswith('.test.log'):
            test = cid.split('.', 2)[2] if cid.count('.') >= 2 else ''
            text = raw.decode('utf-8', 'replace')
            ok = f'test {test} ... ok' in text
            bad = f'test {test} ... FAILED' in text
            if case.get('status') == 'PASS' and (bad or not ok):
                return f'日志里没有 {test} 通过的记录' if not bad else f'日志记录 {test} 失败，与摘要矛盾'
        return None
    try:
        d = json.loads(raw.decode('utf-8-sig'))
    except Exception as e:  # noqa: BLE001
        return f'无法解析：{e}'
    if isinstance(d, dict) and 'cases' in d:
        cs = d.get('cases')
        if not isinstance(cs, list) or not cs:
            return '用例列表为空'
        suite = d.get('suite')
        if suite and summary.get('suite') and str(suite).lower() != str(summary['suite']).lower():
            return f"附件属于 {suite} 套件，不是 {summary['suite']}"
        rid = raw_id(cid, dep)
        hits = [x for x in cs if isinstance(x, dict) and x.get('id') == rid]
        if own:
            if not hits:
                return f'附件里没有用例 {rid}'
            if len(hits) > 1:
                return f'附件里 {rid} 重复 {len(hits)} 次'
            if case.get('status') == 'PASS' and hits[0].get('status') != 'PASS':
                return f"附件记录 {rid} 为 {hits[0].get('status')}，与摘要 PASS 矛盾"
            # 第七轮 W6：附件（分析器原始输出）的结构化数值必须与摘要一致
            if isinstance(hits[0].get('metrics'), dict) or isinstance(case.get('metrics'), dict):
                d2 = _metrics_diff(hits[0].get('metrics'), case.get('metrics'))
                if d2:
                    return f'附件 {rid} 的结构化数值与摘要不符：{d2}'
        return None
    # 第六轮 V5：性能附件按采样协议从原始逐条记录重算（不采信摘要宣称的样本数），与摘要冲突也算无效
    if name == 'play01-diag.json':
        if not isinstance(d, dict) or not isinstance(d.get('samples'), list) or not d['samples'] or not d.get('planned'):
            return '缺少逐次样本'
        if cid.startswith('PLAY-01'):
            probs, re_ = BP.check_play(d, require_protocol=BP.protocol_required(summary.get('commit') if isinstance(summary, dict) else None))
            m = case.get('metrics') or {}
            if not probs and isinstance(m, dict) and 'p50_ms' in m and not BP._close(m.get('p50_ms'), re_.get('p50_ms'), BP.TOL_MS):
                probs.append(f"摘要 P50 {m.get('p50_ms')} 与原始重算 {re_.get('p50_ms')} 不符")
            if not probs and isinstance(m, dict) and m.get('ok') is not None and m.get('ok') != re_.get('ok'):
                probs.append(f"摘要正确次数 {m.get('ok')} 与原始 {re_.get('ok')} 不符")
            if not probs and cid == 'PLAY-01.diag':
                for k, lab in (('received', '收到'), ('failed', '失败'), ('missing', '缺失')):
                    if isinstance(m, dict) and m.get(k) is not None and m.get(k) != re_.get(k):
                        probs.append(f"摘要{lab}次数 {m.get(k)} 与原始 {re_.get(k)} 不符")
                probs += quantile_problems(cid, case, re_)
                probs += threshold_contradiction(case, re_.get('threshold_problems'))
            return '；'.join(probs) or None
        if cid.startswith('PERF-0') and not isinstance(d.get('perf02'), dict):
            return '缺少 perf02 记录'
        return None
    if name == 'perf02-memory.json':
        if not isinstance(d, list) or not d:
            return '缺少内存采样'
        if cid.startswith('PERF-02') or cid.startswith('PERF-03'):
            pd = os.path.join(os.path.dirname(path), 'play01-diag.json')
            try:
                play = json.load(open(pd, encoding='utf-8-sig'))
            except Exception:  # noqa: BLE001
                return '同目录缺少 play01-diag.json，无法核对阶段时刻与切换、取消记录'
            lp = ((summary.get('environment') or {}).get('logical_processors') if isinstance(summary, dict) else None)
            probs, re_ = BP.check_perf02(play, d, lp if BP._num(lp) else None,
                                         require_protocol=BP.protocol_required(summary.get('commit') if isinstance(summary, dict) else None))
            m = case.get('metrics') or {}
            sv = ((m.get('switches') or {}).get('valid') if isinstance(m, dict) else None)
            if not probs and sv is not None and sv != re_.get('switch_valid'):
                probs.append(f"摘要有效切换 {sv} 与原始重算 {re_.get('switch_valid')} 不符")
            cv = ((m.get('cancels') or {}).get('valid') if isinstance(m, dict) else None)
            if not probs and cv is not None and cv != re_.get('cancel_valid'):
                probs.append(f"摘要有效取消 {cv} 与原始重算 {re_.get('cancel_valid')} 不符")
            if not probs and cid == 'PERF-02.ci':
                # 每轮恢复均值（与 CPU）按原始样本重算，与摘要逐轮对照；摘要矛盾 → 证据无效
                wins = {w.get('round'): w for w in (m.get('windows') or []) if isinstance(w, dict) and w.get('kind') == 'recovery'} if isinstance(m, dict) else {}
                for x in re_.get('recovery', []):
                    w = wins.get(x['round'])
                    if w is None:
                        continue
                    if bool(w.get('valid')) != x['valid']:
                        probs.append(f"第 {x['round']} 轮恢复窗口：摘要有效={w.get('valid')}，原始重算有效={x['valid']}")
                        continue
                    if x['valid'] and not BP._close(w.get('mean_mib'), x['mean_mib'], BP.TOL_MIB):
                        probs.append(f"第 {x['round']} 轮恢复均值：摘要 {w.get('mean_mib')} MiB 与原始重算 {x['mean_mib']:.2f} MiB 不符")
                    if x['valid'] and x['cpu_pct'] is not None and w.get('cpu_pct') is not None and not BP._close(w.get('cpu_pct'), x['cpu_pct'], BP.TOL_CPU):
                        probs.append(f"第 {x['round']} 轮恢复 CPU：摘要 {w.get('cpu_pct')}% 与原始重算 {x['cpu_pct']:.3f}% 不符")
                bm = m.get('baseline_mib') if isinstance(m, dict) else None
                if bm is not None and re_.get('baseline_mib') is not None and not BP._close(bm, re_['baseline_mib'], BP.TOL_MIB):
                    probs.append(f"基线均值：摘要 {bm} MiB 与原始重算 {re_['baseline_mib']:.2f} MiB 不符")
                probs += threshold_contradiction(case, re_.get('threshold_problems'))
            return '；'.join(probs) or None
        return None
    if name == 'search10k.json':
        if not isinstance(d, dict) or not isinstance(d.get('samples_ms'), list) or not d['samples_ms']:
            return '缺少逐次耗时'
        probs, re_ = BP.check_search(d, require_protocol=BP.protocol_required(summary.get('commit') if isinstance(summary, dict) else None))
        key = {'BENCH.query_10k': '10k', 'BENCH.query_1k': '1k'}.get(cid)
        if not probs and key and key in re_:
            probs += quantile_problems(cid, case, re_[key], f'（{key}）')
            thr = [x for x in re_.get('threshold_problems', []) if x.startswith(key + '：')]
            probs += threshold_contradiction(case, thr)
        return '；'.join(probs) or None
    if name == 'perf01-idle.json':
        if not isinstance(d, dict) or not d.get('samples'):
            return '缺少空闲采样'
        probs, _ = BP.check_idle(d)
        return '；'.join(probs) or None
    if isinstance(d, (list, dict)) and not d:
        return '内容为空'
    return None


# ---------------------------------------------------------------- 第七轮 W6：四处一致（附件、独立重算、摘要、最终 CSV）
RECOMPUTED = {}  # case_id → 原始样本重算的分位（P50/P95），写完 benchmarks.csv 后再读回核对


def _metrics_diff(a, b, path=''):
    """两份结构化 metrics 的差异（数值按耗时容差比较）；返回第一处差异的描述或 None"""
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                return f'{path}{k} 只在一边出现'
            d = _metrics_diff(a[k], b[k], f'{path}{k}.')
            if d:
                return d
        return None
    if isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            return f'{path.rstrip(".")} 条数 {len(a)} / {len(b)}'
        for i, (x, y) in enumerate(zip(a, b)):
            d = _metrics_diff(x, y, f'{path}{i}.')
            if d:
                return d
        return None
    if BP._num(a) and BP._num(b):
        return None if abs(a - b) <= BP.TOL_MS else f'{path.rstrip(".")} 附件 {a} / 摘要 {b}'
    return None if a == b else f'{path.rstrip(".")} 附件 {a!r} / 摘要 {b!r}'


def _text_value(text, label):
    """摘要文字里「P95 39.5 ms」这类读数：返回 (数值, 允许误差)；没有这项读数返回 None"""
    m = re.search(re.escape(label) + r'\s*(-?[0-9]+(?:\.([0-9]+))?)\s*ms', text or '')
    if not m:
        return None
    dec = len(m.group(2) or '')
    return float(m.group(1)), 0.5 * 10 ** -dec + BP.TOL_MS


def quantile_problems(cid, case, re_, label=''):
    """摘要 metrics 与摘要文字里的 P50/P95 都要与原始重算一致（文字会原样进入最终 CSV）"""
    probs = []
    m = case.get('metrics') if isinstance(case.get('metrics'), dict) else {}
    for k, lab in (('p50_ms', 'P50'), ('p95_ms', 'P95')):
        v = re_.get(k)
        if v is None:
            continue
        if k in m and not BP._close(m.get(k), v, BP.TOL_MS):
            probs.append(f'摘要{label} {lab} {m.get(k)} 与原始重算 {v} 不符')
        t = _text_value(case.get('actual'), lab)
        if t and abs(t[0] - v) > t[1]:
            probs.append(f'摘要文字{label} {lab} {t[0]:g} ms 与原始重算 {v} 不符')
    RECOMPUTED[cid] = {k: re_.get(k) for k in ('p50_ms', 'p95_ms')}
    return probs


def threshold_contradiction(case, thr):
    """摘要判通过、但原始重算超出阈值：证据互相矛盾（完整数据真超标、摘要也判失败的，照常显示未达标）"""
    if thr and case.get('status') == 'PASS':
        return [f"摘要判通过，但原始重算{'；'.join(thr)}"]
    return []


def csv_consistency(out):
    """读回最终 benchmarks.csv：带分位读数的 Rust 行与原始重算一致（第四处）。返回问题列表。"""
    probs = []
    targets = {('切换视频', 'PLAY-01.diag'), ('组合查询', 'BENCH.query_10k')}
    with open(os.path.join(out, 'benchmarks.csv'), encoding='utf-8-sig', newline='') as f:
        rows = list(csv.DictReader(f))
    for scen, cid in sorted(targets):
        ref = RECOMPUTED.get(cid)
        for r in rows:
            if r['场景'] != scen or not r['版本'].startswith('Rust') or r.get('判定') in ('NOT_RUN', '证据无效（不能判定）'):
                continue
            if scen == '切换视频' and 'H.264' not in r['样本']:
                continue
            for k, lab in (('p50_ms', 'P50'), ('p95_ms', 'P95')):
                t = _text_value(r['中位数或汇总值'], lab)
                if t and (not ref or ref.get(k) is None):
                    probs.append(f'{scen}：最终 CSV 有 {lab} 读数，但没有对应的原始重算')
                elif t and abs(t[0] - ref[k]) > t[1]:
                    probs.append(f'{scen}：最终 CSV {lab} {t[0]:g} ms 与原始重算 {ref[k]} 不符')
    return probs


def dep_status(run_dir, rel, verified, bad, summary_path=None):
    """必需附件状态（按精确相对路径）：ok / missing / mismatch / unlisted / foreign（不是同一份清单、同一运行）/ badpath"""
    n = _safe_rel(rel)
    if n is None:
        return 'badpath', os.path.join(run_dir, rel)
    p = os.path.abspath(os.path.join(run_dir, n))
    if p in bad:
        return ('missing' if '缺失' in bad[p] else 'mismatch'), p
    if p not in verified:
        return 'unlisted', p
    if summary_path is not None:
        sv = verified.get(os.path.abspath(summary_path))
        a = verified[p]
        if sv and (a.get('manifest') != sv.get('manifest') or a.get('run_id') != sv.get('run_id')
                   or a.get('run_attempt') != sv.get('run_attempt') or a.get('job') != sv.get('job')):
            return 'foreign', p
    return 'ok', p


DEP_WHY = {'missing': '附件缺失', 'mismatch': '附件校验值与清单不符', 'unlisted': '附件不在已验证的证据清单（按精确路径）',
           'foreign': '附件来自另一份清单或另一次运行', 'badpath': '附件路径无效'}


def load_summaries(root, commit, run_id=None, attempt=None, verified=None, bad=None):
    if verified is None:
        verified, _, mignored = load_manifests(root, commit, run_id, attempt)
    else:
        mignored = []
    if bad is None:
        bad = bad_files(root, mignored)
    cases, used, ignored = {}, [], list(mignored)
    _VERIFIED_REF['v'] = verified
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
        run_dir = os.path.dirname(os.path.abspath(p))
        for c in s.get('cases', []):
            c = dict(c)
            # 证据依赖：必需附件缺失、校验失败或不在已验证清单 → 该用例失去通过资格（记为 NOT_RUN 并写明原因）
            probs = []
            for d, own in case_deps(c):
                stt, path = dep_status(run_dir, d, verified, bad, p)
                if stt != 'ok':
                    probs.append(f'{os.path.relpath(path, root)}：{DEP_WHY[stt]}')
                    continue
                vp = validate_attachment(path, c['id'], d, s, c, own)
                if vp:
                    probs.append(f'{os.path.relpath(path, root)}：{vp}')
            if probs and c.get('status') == 'PASS':
                c['status'] = 'NOT_RUN'
                c['evidence_problem'] = '；'.join(probs)
            elif probs:
                c['evidence_problem'] = '；'.join(probs)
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
            rows.append(f"{r}={c['status']}" + ('（证据失效）' if c.get('evidence_problem') else ''))
            if c['status'] == 'FAIL':
                fails.append(r)
            elif c['status'] != 'PASS':
                missing.append(f"{r}（{c['evidence_problem']}）" if c.get('evidence_problem') else r)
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

    row_cases = []

    def case_val(cid):
        c = cases.get(cid)
        row_cases.append(cid)
        return (c['actual'], c['status'], c['run']) if c else (None, None, None)

    def counts(cid, key=None):
        """结构化次数：(收到, 失败, 缺失, 单位, 来源)；没有对应 metrics → 次数全部「未知」。
        key 指定分组（switches / cancels / recovery / stress），不同单位不相加。"""
        row_cases.append(cid)
        m = (cases.get(cid) or {}).get('metrics')
        if isinstance(m, dict) and key:
            m = m.get(key)
        if not isinstance(m, dict) or 'missing' not in m or not ('received' in m or 'valid' in m):
            return '未知', '未知', '未知', '', ''
        rec = m.get('received', (m.get('planned', 0) or 0) - (m.get('missing', 0) or 0))
        failed = m.get('failed', 0)
        src = f"{cid}.metrics" + (f".{key}" if key else '')
        return str(rec), str(failed), str(m['missing']), m.get('unit', ''), src

    def windows(cid, kind):
        m = (cases.get(cid) or {}).get('metrics') or {}
        return [w for w in m.get('windows', []) if w.get('kind') == kind]

    out_rows = []
    for r in tmpl:
        row_cases.clear()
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
                # 单位按指标分开：峰值按压力窗口（轮）、恢复均值与 CPU 按恢复窗口（轮）；切换与取消（次）另见 PERF-02.ci
                if '峰值' in metric:
                    ws = windows('PERF-02.ci', 'stress')
                    cnt = counts('PERF-02.ci', 'stress')
                    val = '峰值 ' + ' / '.join(f"第{w['round']}轮 {w['peak_mib']:.1f}" if w.get('valid') and w.get('peak_mib') is not None else f"第{w['round']}轮 缺" for w in ws) + ' MiB' if ws else a
                else:
                    ws = windows('PERF-02.ci', 'recovery')
                    cnt = counts('PERF-02.ci', 'recovery')
                    if 'CPU' in metric:
                        val = '恢复 CPU ' + ' / '.join(f"第{w['round']}轮 {w['cpu_pct']:.3f}%" if w.get('valid') and w.get('cpu_pct') is not None else f"第{w['round']}轮 缺" for w in ws) if ws else a
                    else:
                        val = '恢复均值 ' + ' / '.join(f"第{w['round']}轮 {w['mean_mib']:.1f}" if w.get('valid') and w.get('mean_mib') is not None else f"第{w['round']}轮 缺" for w in ws) + ' MiB' if ws else a
                m = (cases.get('PERF-02.ci') or {}).get('metrics') or {}
                sw, cc = m.get('switches') or {}, m.get('cancels') or {}
                if sw:
                    note = f"切换 {sw.get('valid')}/{sw.get('planned')} 次有效，取消 {cc.get('valid')}/{cc.get('planned')} 次有效（单位不同，不相加）"
                n = 3
                verdict = '达标' if s == 'PASS' else '未达标（见 PERF-02.ci 问题）'
        elif scen == '切换视频' and new and 'H.264' in r['样本']:
            a, s, src = case_val('PLAY-01.diag')
            if a:
                val, n, verdict, note = a, 50, ('诊断达标' if s == 'PASS' else '诊断未达标'), '帧回调计时（诊断），不是可见正确画面计时；正式 PLAY-01 需录屏'
                cnt = counts('PLAY-01.diag')
        if verdict == 'NOT_RUN' and not note:
            note = '旧版无自动化入口，需在隔离真机/虚拟机人工测' if not new else '需要真机、冻结库、GPU 或尚未自动化'
        # 只有「因证据问题被撤销的通过」（现为 NOT_RUN）改判证据无效；实测失败的用例照旧显示未达标，附注证据问题
        bad_ev = [(cid, cases[cid]['evidence_problem']) for cid in dict.fromkeys(row_cases)
                  if cases.get(cid, {}).get('evidence_problem') and cases[cid].get('status') == 'NOT_RUN']
        fail_ev = [(cid, cases[cid]['evidence_problem']) for cid in dict.fromkeys(row_cases)
                   if cases.get(cid, {}).get('evidence_problem') and cases[cid].get('status') != 'NOT_RUN']
        if fail_ev and not bad_ev:
            note = (note + '；' if note else '') + '附件问题：' + '；'.join(f'{c}：{w}' for c, w in fail_ev)
        if bad_ev:
            # 证据无效 ≠ 实测未达标：撤销达标，写明原因，计入非零退出
            verdict = '证据无效（不能判定）'
            note = '；'.join(f'{c}：{w}' for c, w in bad_ev)
            cnt, n = ('未知', '', '', '', '原始证据无效，不采信摘要次数'), 0
        unit_n, cnt_src = '', ''
        if cnt is not None:
            total, failed, missing, unit_n, cnt_src = cnt
        elif n:
            # 单次读数（体积、计时列表）：只记录成功的读数，失败与缺失无结构化来源
            total, failed, missing = str(n), ('0' if scen in ('安装', '静置', '进程退出') else '未知'), ('0' if scen in ('安装', '静置', '进程退出') else '未知')
        else:
            total, failed, missing = 'NOT_RUN', '', ''
        row.update({'构建标识': env if verdict != 'NOT_RUN' else '', '实测总次数': total, '失败次数': failed, '缺失次数': missing,
                    '中位数或汇总值': val, '原始记录位置': src or '', '备注或缺测原因': note, '判定': verdict,
                    '计数单位': '' if total in ('NOT_RUN', '', '未知') else (unit_n or '次'),
                    '计数来源': '' if total in ('NOT_RUN', '') else ('无结构化次数记录' if total == '未知' else (cnt_src or '单次原始读数'))})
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
    bad = bad_files(root, mignored)
    cases, used, ignored = load_summaries(root, commit, run_id, attempt, verified=verified, bad=bad)
    problems = [{'case': k, 'problem': v['evidence_problem'], 'run': v.get('run')} for k, v in sorted(cases.items()) if v.get('evidence_problem')]
    counts = acceptance(cases, commit, run_id, out)
    nb = bench(cases, root, commit, run_id, out, attempt, verified=verified)
    csv_probs = csv_consistency(out)
    info = {'commit': commit, 'ci_run': run_id, 'run_attempt': attempt, 'generator_commit': gen or '未提供',
            'manifests_used': manifests, 'verified_files': len(verified), 'summaries_used': used, 'ignored': mignored + ignored,
            'case_count': len(cases), 'acceptance_counts': counts, 'benchmark_rows': nb,
            'evidence_problems': problems, 'bench_protocol': BP.PROTOCOL, 'csv_consistency_problems': csv_probs,
            'manifest_problems': [{'file': os.path.relpath(k, root), 'problem': v} for k, v in sorted(bad.items())]}
    with open(os.path.join(out, 'ledger.json'), 'w', encoding='utf-8') as f:
        json.dump(info, f, ensure_ascii=False, indent=1)
    print(json.dumps(info, ensure_ascii=False, indent=1))
    # 正式验收：已采信运行的必需证据缺失或损坏 → 非零退出（产物照常写出供诊断；预期的失败注入不算）
    # 产物里混入别的提交、运行或重试的清单：说明证据来源被混用，同样非零（第六轮 V5）
    foreign = [x for x in mignored if x[0].endswith('evidence-manifest.json') and any(k in x[1] for k in ('提交', '运行', '重试', '重复清单', '无法解析'))]
    if problems or bad or foreign or csv_probs:
        print(f'证据不完整：{len(problems)} 个用例的必需附件有问题，{len(bad)} 个清单文件缺失或校验失败，{len(foreign)} 份清单来源不符，'
              f'{len(csv_probs)} 处最终 CSV 与原始重算不符', file=sys.stderr)
        sys.exit(3)


if __name__ == '__main__':
    main()
