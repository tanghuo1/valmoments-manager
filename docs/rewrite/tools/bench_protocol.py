"""性能附件的采样协议（台账侧重算）。与 desktop/tools/vmtest/src/bench.rs 的判定规则一一对应，
CI gate-selftest 用 bench_crosscheck.py 把 vmtest 生成的同一组合格与拒绝样本同时交给两端，要求结论一致。

第七轮 W6：合法场景（素材与轮次、轮转表、首帧期望、取消实例数、查询序列与索引规模、阈值、容差）只从
bench-scenario.json 读取，与被测数据分开；样本里自报的期望（expect_frame、config.target_frame、自带的查询序列）
一律不采信，只拿来与场景对照。双端共用的测试向量在 bench-vectors.json。

协议版本写进台账：分位数用「排序后取 ceil(n*p) 位」（与 vmtest 相同）；1 Hz 采样，窗口首尾与相邻间隔 ≤2.5 秒；
摘要数字与原始样本重算的允许误差：耗时 0.05 ms，内存 0.1 MiB，CPU 0.01 个百分点（覆盖舍入）。
摘要宣称的样本数一律不采信：所有数量从原始逐条记录数。
证据问题（返回的问题列表）与「数据完整但未达阈值」（重算结果里的 threshold_problems）分开报告。
"""
import json
import math
import os

HERE = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(HERE, 'bench-scenario.json'), encoding='utf-8') as _f:
    SCENARIO = json.load(_f)
with open(os.path.join(HERE, 'bench-vectors.json'), encoding='utf-8') as _f:
    VECTORS = json.load(_f)

PROTOCOL = SCENARIO['protocol']
_S, _P, _Q, _PL = SCENARIO['sampling'], SCENARIO['perf02'], SCENARIO['search'], SCENARIO['play']
EDGE_MS = _S['edge_ms']
MAX_GAP_MS = _S['max_gap_ms']
MIN_WINDOW_SAMPLES = _S['min_window_samples']
MIN_SPAN_MS = _S['min_span_ms']
ROUNDS, SWITCHES, CANCELS = _P['rounds'], _P['switches_per_round'], _P['cancels_per_round']
CLIPS, PLAY_ROUNDS = len(_PL['clips']), _PL['rounds']
FIRST_FRAME = _PL['first_frame']
SWITCH_TABLE = list(_P['switch_table'])
QUERY_SEQUENCE = list(_Q['query_sequence'])
TOL_MS, TOL_MIB, TOL_CPU = SCENARIO['tolerance']['ms'], SCENARIO['tolerance']['mib'], SCENARIO['tolerance']['cpu_pct']

# 第七轮 W6 残余：按受测提交强制协议 2。协议 2（场景清单 + 切换帧号）从第七轮首个推送提交 1de6395f 起由 bench.ts / vmtest 写出；
# 下列提交的 CI 产物早于协议 2（第一～六轮受测提交、第六轮中间提交 ce20e286 与文档提交 d9ec311b），只对它们容忍缺少 protocol 字段。
# 其余提交（含不认识的提交）一律要求附件声明协议 2：删掉 protocol 字段不再能绕过切换帧号检查。
PRE_PROTOCOL2_COMMITS = frozenset({
    'caec287fef84d18b1e859d0bb3842f5d1cc04bfa',  # 第一轮 run 51926188360
    'bb545fc152316fb54e30089ab3fd0e379e12f6dc',  # 第二轮 run 52065354605
    'fb021a0db1fb58686d11c7f49e18049ac97e4b7a',  # 第三轮 run 52522159292
    'd0b977a89344875e9d093db5b2272f42c64a3f26',  # 第四轮 run 52662786556
    '7fd065c51c9d045452326410c74aee6439dc1bc2',  # 第五轮 run 52709372375
    'ce20e2869617b5ca8f664fc0b38886cea429b55d',  # 第六轮中间提交 run 52761106201
    '99cb3e9aeed7c61c273b6c1f9bab89b9c0ed802e',  # 第六轮 run 52768434755
    'd9ec311bf57ba7e214bbf1cb4963800f32014dd0',  # 第六轮文档提交
})


def protocol_required(commit):
    """受测提交是否必须带协议 2 的附件（不在早期名单里的提交一律必须）。"""
    return bool(commit) and commit not in PRE_PROTOCOL2_COMMITS


def _require_problem(d, required, what):
    if required and (not isinstance(d, dict) or d.get('protocol') != PROTOCOL):
        got = d.get('protocol') if isinstance(d, dict) else None
        return [f"{what}未声明协议 {PROTOCOL}（{'缺 protocol 字段' if got is None else f'声明 {got}'}；受测提交不早于协议 2，必须声明）"]
    return []


def _num(x):
    return isinstance(x, (int, float)) and not isinstance(x, bool) and math.isfinite(x)


def pct(v, p):
    s = sorted(v)
    return s[max(1, math.ceil(p * len(s))) - 1]


def _close(a, b, tol):
    return _num(a) and _num(b) and abs(a - b) <= tol


# ---------------------------------------------------------------- 检索（search10k.json）
def check_search(d, require_protocol=False):
    """10k 与 1k 各 50 次有效耗时；查询序列（含排序）与索引规模逐项对照协议版本；摘要分位与重算一致。返回 (问题列表, 重算)。
    重算里的 threshold_problems 是「数据完整但未达阈值」，不算证据问题。"""
    probs, out = [], {}
    if not isinstance(d, dict):
        return ['不是对象'], out
    seq = d.get('query_sequence')
    if not isinstance(seq, list) or len(seq) != _Q['queries'] or len(set(seq)) < 5:
        probs.append(f"查询序列应为 {_Q['queries']} 条固定查询，实际 {len(seq) if isinstance(seq, list) else '缺失'}")
    if isinstance(seq, list) and seq != QUERY_SEQUENCE:
        diff = [i for i in range(max(len(seq), len(QUERY_SEQUENCE))) if i >= len(seq) or i >= len(QUERY_SEQUENCE) or seq[i] != QUERY_SEQUENCE[i]]
        i = diff[0]
        got = seq[i] if i < len(seq) else '缺'
        probs.append(f'查询序列与协议 {PROTOCOL} 不符：{len(diff)}/{len(QUERY_SEQUENCE)} 条不同（第 {i + 1} 条为 {got!r}，协议为 '
                     f'{QUERY_SEQUENCE[i] if i < len(QUERY_SEQUENCE) else "无"!r}）')
        texts = [x.rpartition('|')[0] if isinstance(x, str) and '|' in x else None for x in seq]
        sorts = [x.rpartition('|')[2] if isinstance(x, str) and '|' in x else None for x in seq]
        bad_t = sum(1 for t in texts if t not in _Q['texts'])
        bad_s = sum(1 for t in sorts if t not in _Q['sorts'])
        if bad_t or bad_s:
            probs.append(f"{bad_t} 条查询词不在协议词表内，{bad_s} 条排序不在协议排序（{'/'.join(_Q['sorts'])}）之内")
    if 'protocol' in d and d.get('protocol') != PROTOCOL:
        probs.append(f"附件声明协议 {d.get('protocol')}，台账协议 {PROTOCOL}")
    elif 'protocol' not in d:
        probs += _require_problem(d, require_protocol, '检索附件')
    thr = []
    for name, blk, n in (('10k', d, _Q['index_sizes']['10k']), ('1k', d.get('n1000') or {}, _Q['index_sizes']['1k'])):
        ms = blk.get('samples_ms') if isinstance(blk, dict) else None
        if not isinstance(ms, list):
            probs.append(f'{name}：缺少逐次耗时')
            continue
        good = [x for x in ms if _num(x) and x > 0]
        if len(ms) != _Q['queries'] or len(good) != _Q['queries']:
            probs.append(f"{name}：逐次耗时应为 {_Q['queries']} 个有效数值，实际 {len(ms)} 个、有效 {len(good)} 个")
            continue
        if blk.get('n') != n or blk.get('queries') != _Q['queries']:
            probs.append(f"{name}：索引规模或查询数与协议不符（n={blk.get('n')}，queries={blk.get('queries')}）")
        p50, p95 = pct(good, 0.5), pct(good, 0.95)
        out[name] = {'p50_ms': p50, 'p95_ms': p95, 'n': len(good)}
        if not (_close(blk.get('p50_ms'), p50, TOL_MS) and _close(blk.get('p95_ms'), p95, TOL_MS)):
            probs.append(f"{name}：摘要分位（P50 {blk.get('p50_ms')}，P95 {blk.get('p95_ms')}）与原始样本重算（{p50:.4f}，{p95:.4f}）不符")
        if p95 > _Q['p95_max_ms']:
            thr.append(f"{name}：P95 {p95:.2f} ms > {_Q['p95_max_ms']:g} ms")
    out['threshold_problems'] = thr
    return probs, out


# ---------------------------------------------------------------- 空闲采样（perf01-idle.json）
def check_idle(d, min_samples=55):
    probs, out = [], {}
    if not isinstance(d, dict) or not isinstance(d.get('samples'), list):
        return ['缺少空闲采样'], out
    s = d['samples']
    ts = [x.get('t') for x in s if isinstance(x, dict)]
    ws = [x.get('ws') for x in s if isinstance(x, dict)]
    if len(ts) != len(s) or not all(_num(t) for t in ts) or not all(_num(w) and w > 0 for w in ws):
        probs.append('样本缺时刻或内存值')
        return probs, out
    if len(set(ts)) != len(ts) or any(b < a for a, b in zip(ts, ts[1:])):
        probs.append('样本时刻重复或乱序')
    if len(s) < min_samples:
        probs.append(f'只有 {len(s)} 个样本（至少 {min_samples}）')
    if d.get('n') != len(s):
        probs.append(f"摘要样本数 {d.get('n')} 与原始 {len(s)} 不符")
    if len(ts) >= 2:
        span = ts[-1] - ts[0]
        gap = max(b - a for a, b in zip(ts, ts[1:]))
        if span < MIN_SPAN_MS:
            probs.append(f'样本只覆盖 {span / 1000:.1f} 秒')
        if gap > MAX_GAP_MS:
            probs.append(f'采样断档 {gap / 1000:.1f} 秒')
    avg = sum(ws) / len(ws) / 1048576 if ws else None
    out = {'avg_mib': avg, 'n': len(s)}
    if avg is not None and not _close(d.get('avg_mib'), avg, TOL_MIB):
        probs.append(f"摘要平均 {d.get('avg_mib')} MiB 与原始重算 {avg:.2f} MiB 不符")
    return probs, out


# ---------------------------------------------------------------- PLAY-01 诊断（play01-diag.json 的 samples）
def check_play(d, require_protocol=False):
    """素材、每轮顺序、首帧期望都对照场景清单；样本自报的 expect_frame / config.target_frame 只用来对照，不当期望。"""
    probs, out = [], {}
    if not isinstance(d, dict) or not isinstance(d.get('samples'), list):
        return ['缺少逐次样本'], out
    cfg = d.get('config') or {}
    if cfg.get('clips') != CLIPS or cfg.get('rounds') != PLAY_ROUNDS:
        probs.append(f"配置 {cfg.get('clips')} 段 × {cfg.get('rounds')} 轮，协议 {CLIPS} × {PLAY_ROUNDS}")
    if 'target_frame' in cfg and cfg.get('target_frame') != FIRST_FRAME:
        probs.append(f"配置自报首帧期望第 {cfg.get('target_frame')} 帧，场景要求第 {FIRST_FRAME} 帧（不采信自报期望）")
    if 'protocol' in d and d.get('protocol') != PROTOCOL:
        probs.append(f"附件声明协议 {d.get('protocol')}，台账协议 {PROTOCOL}")
    elif 'protocol' not in d:
        probs += _require_problem(d, require_protocol, 'PLAY 附件')
    s = d['samples']
    mapping, rev, ok_ms, bad = {}, {}, [], 0
    sets = []
    order = _PL['round_order']
    for r in range(PLAY_ROUNDS):
        rs = [x for x in s if isinstance(x, dict) and x.get('round') == r]
        keys = {x.get('expect') for x in rs}
        sets.append(keys)
        if len(rs) != CLIPS or len(keys) != CLIPS:
            probs.append(f'第 {r + 1} 轮 {len(rs)} 条、{len(keys)} 个不同素材（协议各 {CLIPS}）')
        seq = [x.get('expect') for x in rs]
        if len(rs) == CLIPS and seq != order:
            probs.append(f"第 {r + 1} 轮播放顺序 {''.join(str(x) for x in seq)} 与场景 {''.join(order)} 不符")
    if any(k != sets[0] for k in sets[1:]):
        probs.append('各轮素材集合不同')
    stray = [x for x in s if not (isinstance(x, dict) and isinstance(x.get('round'), int) and 0 <= x['round'] < PLAY_ROUNDS)]
    if stray:
        probs.append(f'{len(stray)} 条记录不属于 1～{PLAY_ROUNDS} 轮')
    unknown = sorted({str(x.get('expect')) for x in s if isinstance(x, dict)} - set(_PL['clips']))
    if unknown:
        probs.append(f"画面码 {'/'.join(unknown)} 不在场景素材 {''.join(_PL['clips'])} 之内")
    for x in s:
        if not isinstance(x, dict):
            continue
        c, e = x.get('clip_id'), x.get('expect')
        if c and e:
            if mapping.setdefault(c, e) != e or rev.setdefault(e, c) != c:
                probs.append(f'素材 {c} 与画面码 {e} 的对应关系不一致')
        code = x.get('code') or {}
        ms = x.get('ms')
        name_ok = isinstance(x.get('clip'), str) and isinstance(e, str) and x['clip'] == _PL['file_name'].format(code=e)
        good = (x.get('correct') is True and code.get('id') == e and e is not None and code.get('frame') == FIRST_FRAME
                and bool(c) and name_ok and _num(ms) and 0 < ms < _PL['timeout_ms'])
        if good:
            ok_ms.append(ms)
        else:
            bad += 1
    planned = CLIPS * PLAY_ROUNDS
    out = {'received': len(s), 'ok': len(ok_ms), 'failed': bad, 'missing': max(0, planned - len(s)), 'threshold_problems': []}
    if len(ok_ms) != planned or bad:
        probs.append(f'正确 {len(ok_ms)}/{planned}，无效 {bad}')
    self_exp = sorted({str(x.get('expect_frame')) for x in s if isinstance(x, dict) and 'expect_frame' in x and x.get('expect_frame') != FIRST_FRAME})
    if self_exp:
        probs.append(f"样本自报首帧期望第 {'/'.join(self_exp)} 帧，场景要求第 {FIRST_FRAME} 帧（不采信样本自定期望）")
    off = [x for x in s if isinstance(x, dict) and (x.get('code') or {}).get('frame') != FIRST_FRAME]
    if off:
        fr = sorted({str((x.get('code') or {}).get('frame')) for x in off})
        probs.append(f"{len(off)} 条首帧为第 {'/'.join(fr)} 帧，场景要求第 {FIRST_FRAME} 帧")
    if ok_ms:
        out['p50_ms'], out['p95_ms'] = pct(ok_ms, 0.5), pct(ok_ms, 0.95)
        if 'p50_ms' in d and not (_close(d.get('p50_ms'), out['p50_ms'], TOL_MS) and _close(d.get('p95_ms'), out['p95_ms'], TOL_MS)):
            probs.append(f"摘要分位（P50 {d.get('p50_ms')}，P95 {d.get('p95_ms')}）与原始重算（{out['p50_ms']}，{out['p95_ms']}）不符")
        if out['p50_ms'] > _PL['p50_max_ms'] or out['p95_ms'] > _PL['p95_max_ms']:
            out['threshold_problems'].append(f"P50 {out['p50_ms']} ms / P95 {out['p95_ms']} ms 超过 {_PL['p50_max_ms']:g} / {_PL['p95_max_ms']:g} ms")
    return probs, out


# ---------------------------------------------------------------- PERF-02/03（play01-diag.json 的 perf02 + perf02-memory.json）
def _coverage(ts, ws_missing, a, b):
    if b <= a:
        return '窗口结束不晚于开始'
    w = [t for t in ts if a <= t <= b]
    if not w:
        return '窗口内没有样本'
    if len(set(w)) != len(w):
        return f'{len(w) - len(set(w))} 个样本时刻重复'
    if ws_missing(a, b):
        return '有样本缺内存值'
    w = sorted(w)
    if w[0] - a > EDGE_MS:
        return f'开头 {(w[0] - a) / 1000:.1f} 秒没有样本'
    if b - w[-1] > EDGE_MS:
        return f'结尾 {(b - w[-1]) / 1000:.1f} 秒没有样本'
    gap = max((y - x for x, y in zip(w, w[1:])), default=0)
    if gap > MAX_GAP_MS:
        return f'中间断档 {gap / 1000:.1f} 秒'
    return None


def _cpu_pct(w, lp):
    """与 bench.rs window() 相同：窗口首末样本 CPU 累计秒数之差 ÷ 跨度秒数 ÷ 逻辑处理器数 × 100"""
    if not lp or len(w) < 2 or not (_num(w[0][2]) and _num(w[-1][2])):
        return None
    span = (w[-1][0] - w[0][0]) / 1000
    if span <= 0 or w[-1][2] < w[0][2]:
        return None
    return 100.0 * (w[-1][2] - w[0][2]) / span / max(float(lp), 1.0)


def check_perf02(play, mem, lp=None, require_protocol=False):
    """返回 (问题列表, 重算)。规则与 bench.rs analyze 的 PERF-02 部分一致。
    第七轮 W6：切换逐轮对照场景轮转表（目标、顺序、次数、实际打开；协议 2 的附件另核首帧），取消逐轮核对 5 个不同的真实任务；
    每轮恢复均值（给出 lp 时连同 CPU）重算后放在 recovery 里，超阈值写 threshold_problems（数据完整但不达标，不是证据问题）。"""
    probs, out = [], {}
    p2 = (play or {}).get('perf02') if isinstance(play, dict) else None
    if not isinstance(p2, dict):
        return ['缺少 perf02 记录'], out
    if not isinstance(mem, list) or not mem:
        return ['缺少内存采样'], out
    samples = []
    for x in mem:
        t = x.get('t') if isinstance(x, dict) else None
        if not _num(t):
            probs.append('有样本缺时刻')
            continue
        w = x.get('ws')
        samples.append((t, w if _num(w) and w > 0 else None, x.get('cpu_seconds')))
    if any(b[0] < a[0] for a, b in zip(samples, samples[1:])):
        probs.append('进程组样本时间倒退（乱序）')
    ts = [s[0] for s in samples]

    def missing(a, b):
        return any(s[1] is None for s in samples if a <= s[0] <= b)

    marks = [(m.get('name'), m.get('t')) for m in p2.get('marks') or [] if isinstance(m, dict)]
    names = [n for n, _ in marks]
    if len(set(names)) != len(names):
        probs.append(f'阶段时刻重复 {len(names) - len(set(names))} 个')
    mk = dict(marks)
    order = ['baseline_start', 'baseline_end'] + [f'round{r}_{k}' for r in range(1, ROUNDS + 1) for k in ('start', 'end', 'recovery_start', 'recovery_end')]
    prev = None
    for n in order:
        t = mk.get(n)
        if not _num(t):
            probs.append(f'缺少阶段时刻 {n}')
            continue
        if prev and (t < prev[1] or (t == prev[1] and not (prev[0].endswith('_end') and n.endswith('_start')))):
            probs.append(f'阶段时刻顺序错误：{prev[0]} → {n}')
        prev = (n, t)
    for r in range(1, ROUNDS + 1):
        e, rs = mk.get(f'round{r}_end'), mk.get(f'round{r}_recovery_start')
        if _num(e) and _num(rs) and not (55000 <= rs - e <= 75000):
            probs.append(f'第 {r} 轮静置 {(rs - e) / 1000:.1f} 秒（协议 60 秒）')
    # 60 秒窗口：基线与三轮恢复
    rec, recovery, base = [], [], None
    for name, a, b in [('基线', 'baseline_start', 'baseline_end')] + [(f'第 {r} 轮恢复', f'round{r}_recovery_start', f'round{r}_recovery_end') for r in range(1, ROUNDS + 1)]:
        a, b = mk.get(a), mk.get(b)
        if not (_num(a) and _num(b)):
            if name != '基线':
                recovery.append({'round': len(recovery) + 1, 'valid': False, 'mean_mib': None, 'cpu_pct': None})
            continue
        w = [s for s in samples if a <= s[0] <= b]
        why = _coverage(ts, missing, a, b)
        if not why and len(w) < MIN_WINDOW_SAMPLES:
            why = f'只有 {len(w)} 个样本（至少 {MIN_WINDOW_SAMPLES}）'
        if not why and w[-1][0] - w[0][0] < MIN_SPAN_MS:
            why = f'只覆盖 {(w[-1][0] - w[0][0]) / 1000:.1f} 秒'
        if why:
            probs.append(f'{name}窗口不合格：{why}')
            if name != '基线':
                recovery.append({'round': len(recovery) + 1, 'valid': False, 'mean_mib': None, 'cpu_pct': None})
        elif name == '基线':
            base = sum(s[1] for s in w) / len(w) / 1048576
        else:
            m = sum(s[1] for s in w) / len(w) / 1048576
            rec.append(m)
            recovery.append({'round': len(recovery) + 1, 'valid': True, 'mean_mib': m, 'cpu_pct': _cpu_pct(w, lp)})
    for r in range(1, ROUNDS + 1):
        a, b = mk.get(f'round{r}_start'), mk.get(f'round{r}_end')
        if _num(a) and _num(b):
            why = _coverage(ts, missing, a, b)
            if why:
                probs.append(f'第 {r} 轮压力窗口不合格：{why}')
    # 切换：每轮 100 个不同序号，逐条有效；素材 ID 与画面码对应关系取自 PLAY 记录
    mapping = {x.get('clip_id'): x.get('expect') for x in (play.get('samples') or []) if isinstance(x, dict) and x.get('clip_id')}
    sw = p2.get('switches') or []
    valid = 0
    for r in range(1, ROUNDS + 1):
        rs = [x for x in sw if isinstance(x, dict) and x.get('round') == r]
        seqs = [x.get('i') for x in rs]
        good = {x.get('i') for x in rs if x.get('ok') is True and _num(x.get('ms')) and 0 < x['ms'] < 5000 and x.get('got') is not None
                and x.get('got') == x.get('expect') and x.get('clip_id') and x.get('clip_id') == x.get('opened')
                and mapping.get(x.get('clip_id')) == x.get('expect') and isinstance(x.get('i'), int) and 0 <= x['i'] < SWITCHES}
        valid += len(good)
        if len(rs) != SWITCHES or len(set(seqs)) != SWITCHES or len(good) != SWITCHES:
            probs.append(f'第 {r} 轮切换 {len(rs)} 条、不同序号 {len(set(seqs))}、有效 {len(good)}（协议各 {SWITCHES}）')
    # W6：轮转表逐轮核对（第 k 条记录必须是序号 k、目标是轮转表第 k 项、实际打开的就是该素材、读到的画面码相同；各段次数与轮转表一致）
    v2 = play.get('protocol') == PROTOCOL or require_protocol
    if require_protocol and play.get('protocol') != PROTOCOL:
        probs += _require_problem(play, True, '切换记录（play01-diag.json）')
    want = {}
    for c in SWITCH_TABLE:
        want[c] = want.get(c, 0) + 1
    for r in range(1, ROUNDS + 1):
        rs = [x for x in sw if isinstance(x, dict) and x.get('round') == r]
        pos_bad = sum(1 for k, x in enumerate(rs) if x.get('i') != k)
        tgt_bad = sum(1 for k, x in enumerate(rs) if k >= len(SWITCH_TABLE) or x.get('expect') != SWITCH_TABLE[k] or x.get('got') != SWITCH_TABLE[k]
                      or mapping.get(x.get('clip_id')) != SWITCH_TABLE[k] or mapping.get(x.get('opened')) != SWITCH_TABLE[k])
        got = {}
        for x in rs:
            o = mapping.get(x.get('opened'))
            got[o] = got.get(o, 0) + 1
        if pos_bad or tgt_bad or got != want:
            dev = '，'.join(f'{k}×{got.get(k, 0)}' for k in sorted(set(got) | set(want), key=str) if got.get(k, 0) != want.get(k, 0))
            probs.append(f'第 {r} 轮切换与轮转表不符：序号错位 {pos_bad} 条，目标/实际打开/画面与轮转表不符 {tgt_bad} 条'
                         + (f'，各段实际打开次数 {dev}（轮转表每段 {SWITCHES // CLIPS} 次）' if dev else ''))
        if v2:
            fb = sum(1 for x in rs if x.get('frame') != _P['switch_first_frame'])
            if fb:
                probs.append(f"第 {r} 轮 {fb} 次切换的首帧不是第 {_P['switch_first_frame']} 帧或缺帧号（协议 {PROTOCOL}）")
    cc = p2.get('cancels') or []
    jobs = {x.get('job_id') for x in cc if isinstance(x, dict) and x.get('job_id')}

    def cancel_ok(x):
        return (isinstance(x, dict) and x.get('job_id') and x.get('started') is True and _num(x.get('progress_at_cancel'))
                and x['progress_at_cancel'] > 0 and x.get('terminal') == 'cancelled')
    goodc = {x.get('job_id') for x in cc if cancel_ok(x)}
    if len(cc) != ROUNDS * CANCELS or len(jobs) != ROUNDS * CANCELS or len(goodc) != ROUNDS * CANCELS:
        probs.append(f'取消 {len(cc)} 条、不同任务 {len(jobs)}、有效 {len(goodc)}（协议 {ROUNDS * CANCELS} 个不同任务）')
    for r in range(1, ROUNDS + 1):
        rc = [x for x in cc if isinstance(x, dict) and x.get('round') == r]
        rj = {x.get('job_id') for x in rc if x.get('job_id')}
        rg = {x.get('job_id') for x in rc if cancel_ok(x)}
        ks = sorted({x.get('k') for x in rc}, key=str)
        if len(rc) != CANCELS or len(rj) != CANCELS or len(rg) != CANCELS or ks != list(range(CANCELS)):
            probs.append(f'第 {r} 轮取消 {len(rc)} 条、不同任务 {len(rj)}、有效 {len(rg)}（协议每轮 {CANCELS} 个不同的真实任务，序号 0～{CANCELS - 1}）')
    if p2.get('errors'):
        probs.append(f"记录到 {len(p2['errors'])} 个错误")
    thr = []
    for x in recovery:
        if x['valid'] and x['mean_mib'] > _P['recovery_mean_max_mib']:
            thr.append(f"第 {x['round']} 轮恢复内存 {x['mean_mib']:.1f} MiB > {_P['recovery_mean_max_mib']:g}")
        if x['valid'] and x['cpu_pct'] is not None and x['cpu_pct'] >= _P['recovery_cpu_max_pct']:
            thr.append(f"第 {x['round']} 轮恢复 CPU {x['cpu_pct']:.3f}% ≥ {_P['recovery_cpu_max_pct']:g}%")
    out = {'switch_valid': valid, 'cancel_valid': len(goodc), 'recovery_mean_mib': rec, 'recovery': recovery, 'baseline_mib': base,
           'threshold_problems': thr}
    return probs, out


def good_fixture():
    """与 bench.rs good_fixture() 同形的合格样本（台账自检用）：返回 (play01-diag 内容, perf02-memory 内容)"""
    L = lambda i: chr(ord('d') + i % 10)  # noqa: E731
    samples = [{'round': i // 10, 'clip': f'bench-{L(i)}.mp4', 'clip_id': f'c-{L(i)}', 'expect': L(i), 'ms': 40.0 + i % 7, 'correct': True,
                'code': {'id': L(i), 'frame': 0}} for i in range(50)]
    t0 = 1_700_000_000_000
    t = t0 + 60_000
    marks = [{'name': 'baseline_start', 't': t}]
    t += 60_000
    marks.append({'name': 'baseline_end', 't': t})
    switches, cancels = [], []
    for r in range(1, ROUNDS + 1):
        marks.append({'name': f'round{r}_start', 't': t}); t += 90_000
        marks.append({'name': f'round{r}_end', 't': t}); t += 60_000
        marks.append({'name': f'round{r}_recovery_start', 't': t}); t += 60_000
        marks.append({'name': f'round{r}_recovery_end', 't': t})
        switches += [{'round': r, 'i': i, 'clip_id': f'c-{L(i)}', 'opened': f'c-{L(i)}', 'expect': L(i), 'got': L(i), 'frame': 0, 'ok': True, 'ms': 50.0}
                     for i in range(SWITCHES)]
        cancels += [{'round': r, 'k': k, 'job_id': f'j{r}{k}', 'started': True, 'progress_at_cancel': 0.1, 'terminal': 'cancelled', 'error': None} for k in range(CANCELS)]
    play = {'protocol': PROTOCOL, 'config': {'rounds': 5, 'clips': 10}, 'found_clips': 10, 'planned': 50, 'samples': samples,
            'perf02': {'marks': marks, 'errors': [], 'switches': switches, 'cancels': cancels}}
    end = t + 5_000
    mem = [{'t': t0 + k * 1000, 'ws': 70.0 * 1048576, 'cpu_seconds': k * 0.002, 'procs': 7} for k in range((end - t0) // 1000 + 1)]
    return play, mem


def idle_fixture(n=61):
    s = [{'t': 1_700_000_000_000 + k * 1000, 'ws': 64.0 * 1048576, 'cpu_seconds': 1 + k * 0.001, 'procs': 7} for k in range(n)]
    return {'samples': s, 'n': n, 'avg_mib': 64.0, 'cpu_pct': 0.1, 'peak_mib': 64.0, 'max_procs': 7}
