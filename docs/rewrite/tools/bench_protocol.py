"""性能附件的采样协议（台账侧重算）。与 desktop/tools/vmtest/src/bench.rs 的判定规则一一对应，
CI gate-selftest 用 bench_crosscheck.py 把 vmtest 生成的同一组合格与拒绝样本同时交给两端，要求结论一致。

协议版本写进台账：分位数用「排序后取 ceil(n*p) 位」（与 vmtest 相同）；1 Hz 采样，窗口首尾与相邻间隔 ≤2.5 秒；
摘要数字与原始样本重算的允许误差：耗时 0.05 ms，内存 0.1 MiB，CPU 0.01 个百分点（覆盖舍入）。
摘要宣称的样本数一律不采信：所有数量从原始逐条记录数。
"""
import math

PROTOCOL = 'vm-bench-protocol/1'
EDGE_MS = 2500
MAX_GAP_MS = 2500
MIN_WINDOW_SAMPLES = 50
MIN_SPAN_MS = 55000
ROUNDS, SWITCHES, CANCELS = 3, 100, 5
CLIPS, PLAY_ROUNDS = 10, 5
TOL_MS, TOL_MIB, TOL_CPU = 0.05, 0.1, 0.01


def _num(x):
    return isinstance(x, (int, float)) and not isinstance(x, bool) and math.isfinite(x)


def pct(v, p):
    s = sorted(v)
    return s[max(1, math.ceil(p * len(s))) - 1]


def _close(a, b, tol):
    return _num(a) and _num(b) and abs(a - b) <= tol


# ---------------------------------------------------------------- 检索（search10k.json）
def check_search(d):
    """10k 与 1k 各 50 次有效耗时、同一固定查询序列；摘要分位与重算一致。返回 (问题列表, 重算)"""
    probs, out = [], {}
    if not isinstance(d, dict):
        return ['不是对象'], out
    seq = d.get('query_sequence')
    if not isinstance(seq, list) or len(seq) != 50 or len(set(seq)) < 5:
        probs.append(f"查询序列应为 50 条固定查询，实际 {len(seq) if isinstance(seq, list) else '缺失'}")
    for name, blk, n in (('10k', d, 10000), ('1k', d.get('n1000') or {}, 1000)):
        ms = blk.get('samples_ms') if isinstance(blk, dict) else None
        if not isinstance(ms, list):
            probs.append(f'{name}：缺少逐次耗时')
            continue
        good = [x for x in ms if _num(x) and x > 0]
        if len(ms) != 50 or len(good) != 50:
            probs.append(f'{name}：逐次耗时应为 50 个有效数值，实际 {len(ms)} 个、有效 {len(good)} 个')
            continue
        if blk.get('n') != n or blk.get('queries') != 50:
            probs.append(f"{name}：索引规模或查询数与协议不符（n={blk.get('n')}，queries={blk.get('queries')}）")
        p50, p95 = pct(good, 0.5), pct(good, 0.95)
        out[name] = {'p50_ms': p50, 'p95_ms': p95, 'n': len(good)}
        if not (_close(blk.get('p50_ms'), p50, TOL_MS) and _close(blk.get('p95_ms'), p95, TOL_MS)):
            probs.append(f"{name}：摘要分位（P50 {blk.get('p50_ms')}，P95 {blk.get('p95_ms')}）与原始样本重算（{p50:.4f}，{p95:.4f}）不符")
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
def check_play(d):
    probs, out = [], {}
    if not isinstance(d, dict) or not isinstance(d.get('samples'), list):
        return ['缺少逐次样本'], out
    cfg = d.get('config') or {}
    if cfg.get('clips') != CLIPS or cfg.get('rounds') != PLAY_ROUNDS:
        probs.append(f"配置 {cfg.get('clips')} 段 × {cfg.get('rounds')} 轮，协议 {CLIPS} × {PLAY_ROUNDS}")
    target = cfg.get('target_frame', 0)
    s = d['samples']
    mapping, rev, ok_ms, bad = {}, {}, [], 0
    sets = []
    for r in range(PLAY_ROUNDS):
        rs = [x for x in s if isinstance(x, dict) and x.get('round') == r]
        keys = {x.get('expect') for x in rs}
        sets.append(keys)
        if len(rs) != CLIPS or len(keys) != CLIPS:
            probs.append(f'第 {r + 1} 轮 {len(rs)} 条、{len(keys)} 个不同素材（协议各 {CLIPS}）')
    if any(k != sets[0] for k in sets[1:]):
        probs.append('各轮素材集合不同')
    stray = [x for x in s if not (isinstance(x, dict) and isinstance(x.get('round'), int) and 0 <= x['round'] < PLAY_ROUNDS)]
    if stray:
        probs.append(f'{len(stray)} 条记录不属于 1～{PLAY_ROUNDS} 轮')
    for x in s:
        if not isinstance(x, dict):
            continue
        c, e = x.get('clip_id'), x.get('expect')
        if c and e:
            if mapping.setdefault(c, e) != e or rev.setdefault(e, c) != c:
                probs.append(f'素材 {c} 与画面码 {e} 的对应关系不一致')
        code = x.get('code') or {}
        ms = x.get('ms')
        name_ok = isinstance(x.get('clip'), str) and isinstance(e, str) and x['clip'].rsplit('.', 1)[0].endswith(e)
        good = (x.get('correct') is True and code.get('id') == e and e is not None and code.get('frame') == x.get('expect_frame', target)
                and bool(c) and name_ok and _num(ms) and 0 < ms < 5000)
        if good:
            ok_ms.append(ms)
        else:
            bad += 1
    planned = CLIPS * PLAY_ROUNDS
    out = {'received': len(s), 'ok': len(ok_ms), 'failed': bad}
    if len(ok_ms) != planned or bad:
        probs.append(f'正确 {len(ok_ms)}/{planned}，无效 {bad}')
    if ok_ms:
        out['p50_ms'], out['p95_ms'] = pct(ok_ms, 0.5), pct(ok_ms, 0.95)
        if 'p50_ms' in d and not (_close(d.get('p50_ms'), out['p50_ms'], TOL_MS) and _close(d.get('p95_ms'), out['p95_ms'], TOL_MS)):
            probs.append(f"摘要分位（P50 {d.get('p50_ms')}，P95 {d.get('p95_ms')}）与原始重算（{out['p50_ms']}，{out['p95_ms']}）不符")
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


def check_perf02(play, mem):
    """返回 (问题列表, 重算)。规则与 bench.rs analyze 的 PERF-02 部分一致。"""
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
    rec = []
    for name, a, b in [('基线', 'baseline_start', 'baseline_end')] + [(f'第 {r} 轮恢复', f'round{r}_recovery_start', f'round{r}_recovery_end') for r in range(1, ROUNDS + 1)]:
        a, b = mk.get(a), mk.get(b)
        if not (_num(a) and _num(b)):
            continue
        w = [s for s in samples if a <= s[0] <= b]
        why = _coverage(ts, missing, a, b)
        if not why and len(w) < MIN_WINDOW_SAMPLES:
            why = f'只有 {len(w)} 个样本（至少 {MIN_WINDOW_SAMPLES}）'
        if not why and w[-1][0] - w[0][0] < MIN_SPAN_MS:
            why = f'只覆盖 {(w[-1][0] - w[0][0]) / 1000:.1f} 秒'
        if why:
            probs.append(f'{name}窗口不合格：{why}')
        elif name != '基线':
            rec.append(sum(s[1] for s in w) / len(w) / 1048576)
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
    cc = p2.get('cancels') or []
    jobs = {x.get('job_id') for x in cc if isinstance(x, dict) and x.get('job_id')}
    goodc = {x.get('job_id') for x in cc if isinstance(x, dict) and x.get('started') is True and _num(x.get('progress_at_cancel'))
             and x['progress_at_cancel'] > 0 and x.get('terminal') == 'cancelled'}
    if len(cc) != ROUNDS * CANCELS or len(jobs) != ROUNDS * CANCELS or len(goodc) != ROUNDS * CANCELS:
        probs.append(f'取消 {len(cc)} 条、不同任务 {len(jobs)}、有效 {len(goodc)}（协议 {ROUNDS * CANCELS} 个不同任务）')
    if p2.get('errors'):
        probs.append(f"记录到 {len(p2['errors'])} 个错误")
    out = {'switch_valid': valid, 'cancel_valid': len(goodc), 'recovery_mean_mib': rec}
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
        switches += [{'round': r, 'i': i, 'clip_id': f'c-{L(i)}', 'opened': f'c-{L(i)}', 'expect': L(i), 'got': L(i), 'ok': True, 'ms': 50.0} for i in range(SWITCHES)]
        cancels += [{'round': r, 'k': k, 'job_id': f'j{r}{k}', 'started': True, 'progress_at_cancel': 0.1, 'terminal': 'cancelled', 'error': None} for k in range(CANCELS)]
    play = {'config': {'rounds': 5, 'clips': 10}, 'found_clips': 10, 'planned': 50, 'samples': samples,
            'perf02': {'marks': marks, 'errors': [], 'switches': switches, 'cancels': cancels}}
    end = t + 5_000
    mem = [{'t': t0 + k * 1000, 'ws': 70.0 * 1048576, 'cpu_seconds': k * 0.002, 'procs': 7} for k in range((end - t0) // 1000 + 1)]
    return play, mem


def idle_fixture(n=61):
    s = [{'t': 1_700_000_000_000 + k * 1000, 'ws': 64.0 * 1048576, 'cpu_seconds': 1 + k * 0.001, 'procs': 7} for k in range(n)]
    return {'samples': s, 'n': n, 'avg_mib': 64.0, 'cpu_pct': 0.1, 'peak_mib': 64.0, 'max_procs': 7}
