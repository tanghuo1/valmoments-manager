<script lang="ts">
  // 首页：素材库快剪。左 41% 素材（两列卡片/紧凑列表，虚拟滚动），右 59% 原片信息、预览、播放控制、区间、画幅；底栏选片篮。
  import { onMount, tick, untrack } from 'svelte';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { api, hint, onLibrary, thumbUrl } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { ClipSummary, Query } from '../lib/types';
  import { fmtBytes, fmtDate, fmtTime, killLabel, ptsToSec, secToPts, ptsStr } from '../lib/pts';
  import Icon from '../components/Icon.svelte';
  import Preview from '../components/Preview.svelte';
  import RangeBar from '../components/RangeBar.svelte';
  import { IDLE, type Player, type PlayerSnapshot } from '../lib/player';
  import { SearchTracer, applyMore, applyReload, newRequestId, type LibView } from '../lib/searchflow';

  let { onexport, onworkbench, ontemplates }: { onexport: (req: Record<string, unknown>) => void; onworkbench: () => void; ontemplates: () => void } = $props();

  const CATS: [string, string][] = [['all', '全部'], ['fav', '收藏'], ['5', '五杀'], ['4', '四杀'], ['3', '三杀'], ['kill', '击杀集锦'], ['death', '死亡集锦'], ['other', '其他']];
  const SORTS: [string, string][] = [['new', '最新'], ['old', '最早'], ['kills', '击杀数'], ['long', '最长'], ['big', '最大']];

  let category = $state(app.boot?.prefs['ui.category'] ?? 'all');
  let sort = $state(app.boot?.prefs['ui.sort'] ?? app.boot?.prefs['legacy.sort'] ?? 'new');
  let days = $state<number | null>(null);
  let grid = $state((app.boot?.prefs['ui.grid'] ?? app.boot?.prefs['legacy.grid'] ?? 'true') === 'true');
  let matchKey = $state<string | null>(null);
  let items = $state<ClipSummary[]>([]);
  let total = $state(0);
  let counts = $state<Record<string, number>>({});
  let hiddenSel = $state(0);
  let nextOffset = $state<number | null>(null);
  let seq = 0;
  let version = 0;
  // 第七轮 A：请求时间线（5 个时点 + 回包带回的后端三段），挂到 window.__vmSearchTrace 供测试和基准读取
  const tracer = new SearchTracer();
  (globalThis as any).__vmSearchTrace = tracer;
  let currentRid: string | null = null;
  let filterAt = 0;
  let lastSend = 0;
  let loading = $state(false);
  let listEl: HTMLDivElement | undefined = $state();
  let scrollTop = $state(0);
  let viewH = $state(600);
  let listW = $state(400);
  let player = $state<Player>();
  // 播放器快照：唯一的界面状态来源（单一订阅），含会话序号与媒体版本；切片时立即变成新会话的空状态
  let snap = $state.raw<PlayerSnapshot>(IDLE);
  let autoplay = $state((app.boot?.prefs['ui.autoplay'] ?? app.boot?.prefs['legacy.autoplay'] ?? 'true') === 'true');
  let savedScroll = 0;
  let volume = $state(Number(app.boot?.prefs['ui.volume'] ?? app.boot?.prefs['legacy.volume'] ?? 80));
  let rate = $state(1);
  let loop = $state(false);
  let autoNext = $state((app.boot?.prefs['ui.auto_next'] ?? app.boot?.prefs['legacy.auto_next'] ?? 'false') === 'true');
  $effect(() => { player?.setVolume(volume / 100); void api.setPref('ui.volume', String(volume)); });
  $effect(() => { player?.setRate(rate); });
  $effect(() => { void api.setPref('ui.auto_next', String(autoNext)); });
  $effect(() => {
    if (!player) return;
    player.loopRange = loop && range && v ? [inSec, outSec] : null;
    // 连播：显式开启后，即使关闭了「选中即播放」也会播放下一条
    player.onEnded = autoNext ? () => {
      const i = items.findIndex((c) => c.id === app.previewId);
      const nx = items[i + 1];
      if (nx) void show(nx, true);
    } : null;
  });
  async function proxy() {
    if (!app.previewId) return;
    await api.makeProxy(app.previewId).catch((e) => app.toast(hint(e), 'error'));
    app.toast('正在后台生成预览代理，完成后重新打开即可', 'info');
  }

  const cols = $derived(grid ? (listW > 420 ? 2 : 1) : 1);
  const rowH = $derived(grid ? Math.round((listW / cols - 12) * 9 / 16) + 58 : 58);

  function query(offset: number, limit = 60): Query {
    const s = ++seq;
    const rid = newRequestId(s);
    currentRid = rid;
    // 提交时点：最近一次输入/筛选操作（还没被前一次请求认领）；否则就是此刻（例如库变化触发的刷新）
    const now = performance.now();
    const typed = Math.max(app.searchAt, filterAt);
    tracer.begin({ request_id: rid, seq: s, text: app.search, sort, submit: typed > lastSend ? typed : now });
    lastSend = now;
    return {
      request_id: rid,
      seq: s,
      text: app.search,
      category: matchKey ? null : category,
      days: matchKey ? null : days,
      tz_offset_min: -new Date().getTimezoneOffset(),
      sort,
      offset,
      limit,
      index_version: version,
      after_id: items.length ? items[items.length - 1].id : null,
      match_key: matchKey,
    };
  }

  export async function reload(keep = false) {
    const want = keep ? Math.max(60, items.length) : 60;
    const q = query(0, want);
    const rid = q.request_id!;
    loading = true;
    tracer.get(rid)!.send = performance.now();
    let err = '';
    const r = await api.search(q, app.basket).catch((e) => ((err = hint(e)), app.toast(err, 'error'), null));
    tracer.received(rid, r, performance.now(), err);
    loading = false;
    if (!r) return;
    // 查询变更后丢弃旧回包：不改列表、首屏、选中项和播放对象（规则见 lib/searchflow.ts，单测覆盖）
    const next = applyReload(libView(), r, { seq, requestId: currentRid });
    if (!next) return tracer.settle(rid, 'stale');
    setLibView(next);
    if (!keep && listEl) listEl.scrollTop = 0;
    tracer.settle(rid, 'applied');
    await tick();
    tracer.mark(rid, 'list', performance.now());
    // 首屏可见：列表 DOM 已更新后的下一帧绘制（两次 rAF，第二次回调时上一帧已提交）
    requestAnimationFrame(() => requestAnimationFrame(() => tracer.mark(rid, 'visible', performance.now())));
  }

  function libView(): LibView {
    return { items, total, counts, hiddenSel, nextOffset, version, highlight: app.highlight, previewId: app.previewId, previewClip: app.previewClip, playingId: snap.info?.clip_id ?? null };
  }
  function setLibView(n: LibView) {
    items = n.items;
    total = n.total;
    counts = n.counts;
    hiddenSel = n.hiddenSel;
    nextOffset = n.nextOffset;
    version = n.version;
    if (n.previewClip !== app.previewClip) app.previewClip = n.previewClip;
  }

  async function more() {
    if (loading || nextOffset == null) return;
    loading = true;
    const q = query(nextOffset);
    const rid = q.request_id!;
    tracer.get(rid)!.send = performance.now();
    const r = await api.search(q, app.basket).catch(() => null);
    tracer.received(rid, r, performance.now(), r ? undefined : '翻页失败');
    loading = false;
    if (!r) return;
    const next = applyMore(libView(), r, { seq, requestId: currentRid }); // 版本变化重新定位，不重复追加
    if (!next) return tracer.settle(rid, 'stale');
    setLibView(next);
    tracer.settle(rid, 'applied');
    await tick();
    tracer.mark(rid, 'list', performance.now());
    requestAnimationFrame(() => requestAnimationFrame(() => tracer.mark(rid, 'visible', performance.now())));
  }

  $effect(() => {
    app.search; category; sort; days; matchKey;
    untrack(() => void reload()); // reload 读写 items，必须脱离依赖追踪，否则形成更新循环
  });

  onMount(() => {
    const un = onLibrary(() => reload(true));
    const ro = new ResizeObserver(() => {
      if (listEl) { viewH = listEl.clientHeight; listW = listEl.clientWidth; }
    });
    if (listEl) ro.observe(listEl);
    return () => { un.then((f) => f()); ro.disconnect(); };
  });
  $effect(() => {
    if (!player) return;
    const off = player.on((s) => (snap = s));
    return () => off();
  });
  $effect(() => { if (player) player.autoplay = autoplay; });

  // 页面隐藏（进入工程、模板、设置、导出）：停播并释放解码会话；回来时在原位置暂停恢复
  let parked: { id: string; t: number } | null = null;
  $effect(() => {
    const visible = app.page === 'library';
    untrack(() => {
      if (!player) return;
      if (!visible) {
        if (snap.info) parked = { id: snap.info.clip_id, t: player.time };
        player.suspend();
      } else if (parked) {
        const p = parked;
        parked = null;
        if (app.previewId === p.id) void player.open(p.id, { play: false, at: p.t });
      }
    });
  });

  // 虚拟列表
  const rows = $derived(Math.ceil(items.length / cols));
  const first = $derived(Math.max(0, Math.floor(scrollTop / rowH) - 2));
  const last = $derived(Math.min(rows, Math.ceil((scrollTop + viewH) / rowH) + 2));
  const visible = $derived(items.slice(first * cols, last * cols).map((c, i) => ({ c, i: first * cols + i })));
  function onScroll() {
    if (!listEl) return;
    scrollTop = listEl.scrollTop;
    if (scrollTop + viewH > rows * rowH - rowH * 3) void more();
  }

  // ---------------- 选择与播放
  async function show(c: ClipSummary, play?: boolean, e?: MouseEvent) {
    const click = e ? e.timeStamp : performance.now();
    app.highlight = c.id;
    app.previewId = c.id;
    app.previewClip = c;
    if (app.narrow === 'narrow') app.narrowShowPreview = true;
    if (!app.ranges[c.id] && c.duration_ms) {
      // 区间在打开后按探测结果补齐
    }
    const ok = await player?.open(c.id, { play: play ?? autoplay, clickMs: click });
    if (ok && player?.info && player.info.clip_id === c.id && !app.ranges[c.id]) {
      const v = player.info.probe.video;
      app.ranges = { ...app.ranges, [c.id]: { in: String(v.start_pts), out: String(BigInt(v.start_pts) + BigInt(v.duration_pts)) } };
    }
  }
  function pick(c: ClipSummary, e: MouseEvent) {
    e.stopPropagation();
    if (e.shiftKey && app.basket.length) {
      // Shift：按当前排序从上一个勾选项连续选
      const lastId = app.basket[app.basket.length - 1];
      const a = items.findIndex((x) => x.id === lastId), b = items.findIndex((x) => x.id === c.id);
      if (a >= 0 && b >= 0) { app.addBasket(items.slice(Math.min(a, b), Math.max(a, b) + 1)); return; }
    }
    app.toggleBasket(c);
  }
  async function fav(c: ClipSummary, e: MouseEvent) {
    e.stopPropagation();
    await api.setAnnotation(c.id, { favorite: !c.favorite }).catch((er) => app.toast(hint(er), 'error'));
  }

  const info = $derived(snap.info);
  const v = $derived(info?.probe.video);
  const range = $derived(app.previewId ? app.ranges[app.previewId] : null);
  const inSec = $derived(v && range ? ptsToSec(range.in, v.time_base, v.start_pts) : 0);
  const outSec = $derived(v && range ? ptsToSec(range.out, v.time_base, v.start_pts) : 0);
  const dur = $derived(v ? ptsToSec(v.duration_pts, v.time_base, 0) : 0);
  const outSize = $derived.by(() => {
    if (!info) return '';
    if (app.aspect === 'stretch') return `${Math.round(app.outHeight * 16 / 9) & ~1} × ${app.outHeight}`;
    return `${info.display_w} × ${info.display_h}`;
  });

  function setRange(a: number, b: number) {
    if (!v || !app.previewId) return;
    const ip = secToPts(a, v.time_base, v.start_pts), op = secToPts(b, v.time_base, v.start_pts);
    if (op <= ip) return;
    app.ranges = { ...app.ranges, [app.previewId]: { in: ptsStr(ip), out: ptsStr(op) } };
  }
  // I/O 只写入「当前显示的那段素材」：帧定位结果必须属于发起时的会话与当前预览素材
  async function mark(which: 'in' | 'out') {
    const id = app.previewId;
    const fr = await player?.markAt();
    if (!fr || !id || app.previewId !== id || fr.clip_id !== id) return;
    const r = app.ranges[id];
    if (!r) return;
    if (which === 'in') {
      if (BigInt(fr.start_pts) >= BigInt(r.out)) return app.toast('入点必须早于出点', 'error');
      app.ranges = { ...app.ranges, [id]: { in: fr.start_pts, out: r.out } };
    } else {
      if (BigInt(fr.end_pts) <= BigInt(r.in)) return app.toast('出点必须晚于入点（至少一帧）', 'error');
      app.ranges = { ...app.ranges, [id]: { in: r.in, out: fr.end_pts } };
    }
  }
  const markIn = () => mark('in');
  const markOut = () => mark('out');
  async function capture() {
    if (!info) return;
    const sw = app.aspect === 'stretch' ? Math.round(app.outHeight * 16 / 9) & ~1 : undefined;
    const p = await api.captureFrame(info.clip_id, snap.time, sw, sw ? app.outHeight : undefined).catch((e) => (app.toast(hint(e), 'error'), null));
    if (p) app.toast('截图已保存', 'ok', { label: '打开位置', run: () => api.revealPath(p) });
  }
  function exportSingle() {
    if (!app.previewId || !range || !info || info.clip_id !== app.previewId) return;
    // 画布由 Rust 按源几何统一计算（原始比例计入 SAR 与旋转；拉伸为 16:9）
    const aspect = app.aspect === 'stretch' ? 'wide16x9' : 'original';
    const height = app.aspect === 'stretch' ? app.outHeight : info.display_h;
    onexport({ clip_id: app.previewId, in_pts: range.in, out_pts: range.out, fit: 'stretch', aspect, height, fps: 60 });
  }

  async function recycleHighlight() {
    const id = app.highlight;
    const c = items.find((x) => x.id === id);
    if (!id || !c) return;
    // 先冻结操作快照（文件身份、大小、修改时间、内容签名、工程引用），确认的就是这份快照；执行前后端逐项重核
    const plan = await api.planFiles([id], 'recycle').catch((e) => (app.toast(hint(e), 'error'), null));
    if (!plan || !plan.items.length) return;
    const it = plan.items[0];
    if (it.blocked) return app.toast(it.blocked, 'error');
    const ok = await app.confirm({ title: '移到回收站', body: '只移动这一个文件，可在回收站还原。', items: [it.path], ok: '移到回收站', danger: true });
    if (!ok) return;
    const res = await api.applyFiles(plan);
    app.toast(res[0]?.ok ? '已移到回收站' : res[0]?.message ?? '失败', res[0]?.ok ? 'ok' : 'error');
  }

  // ---------------- 键盘（焦点在列表区域时）
  function listKey(e: KeyboardEvent) {
    if ((e.target as HTMLElement).closest('input,select,textarea')) return;
    const idx = items.findIndex((c) => c.id === app.highlight);
    const move = (d: number) => {
      e.preventDefault();
      const n = Math.max(0, Math.min(items.length - 1, (idx < 0 ? 0 : idx) + d));
      const c = items[n];
      if (!c) return;
      app.highlight = c.id;
      void show(c);
      const top = Math.floor(n / cols) * rowH;
      if (listEl && (top < listEl.scrollTop || top + rowH > listEl.scrollTop + viewH)) listEl.scrollTop = top - viewH / 2;
    };
    if (e.key === 'ArrowDown') move(cols);
    else if (e.key === 'ArrowUp') move(-cols);
    else if (e.key === 'ArrowRight' && cols > 1) move(1);
    else if (e.key === 'ArrowLeft' && cols > 1) move(-1);
    else if (e.key === 'Enter' && idx >= 0) { e.preventDefault(); void show(items[idx], true); }
    else if (e.key === 'Delete' && idx >= 0) { e.preventDefault(); void recycleHighlight(); }
  }
  function playerKey(e: KeyboardEvent) {
    if ((e.target as HTMLElement).closest('input,select,textarea,button')) {
      if (e.key !== ' ' || (e.target as HTMLElement).tagName !== 'BUTTON') return;
    }
    if (e.key === ' ') { e.preventDefault(); player?.togglePlay(); }
    else if (e.key === 'ArrowRight') { e.preventDefault(); void player?.step('next'); }
    else if (e.key === 'ArrowLeft') { e.preventDefault(); void player?.step('prev'); }
    else if (e.key.toLowerCase() === 'i') { e.preventDefault(); void markIn(); }
    else if (e.key.toLowerCase() === 'o') { e.preventDefault(); void markOut(); }
  }

  // ---------------- 空库
  async function chooseDir() {
    const d = await openDialog({ directory: true, multiple: false, title: '选择录像目录' });
    if (typeof d === 'string') { await api.addSource(d).catch((e) => app.toast(hint(e), 'error')); app.toast('已添加目录，正在扫描…', 'ok'); }
  }
  async function addVideo() {
    const f = await openDialog({ multiple: true, title: '添加视频', filters: [{ name: '视频', extensions: ['mp4', 'mov', 'mkv', 'webm', 'm4v'] }] });
    const list = Array.isArray(f) ? f : f ? [f] : [];
    const dirs = [...new Set(list.map((p) => p.replace(/[\\/][^\\/]*$/, '')))];
    for (const d of dirs) await api.addSource(d).catch((e) => app.toast(hint(e), 'error'));
    if (dirs.length) app.toast('已添加所在目录，正在扫描…', 'ok');
  }

  // 选片篮统计
  const basketDur = $derived(app.basket.reduce((s, id) => {
    const r = app.ranges[id];
    const c = app.basketInfo[id];
    if (r && id === app.previewId && v) return s + ptsToSec(r.out, v.time_base, 0) - ptsToSec(r.in, v.time_base, 0);
    return s + (c?.duration_ms ?? 0) / 1000;
  }, 0));
  const basketSize = $derived(app.basket.reduce((s, id) => s + (app.basketInfo[id]?.size ?? 0), 0));

  async function batchFav() {
    const ids = [...app.basket];
    for (const id of ids) await api.setAnnotation(id, { favorite: true });
    app.toast(`已收藏 ${ids.length} 段`, 'ok');
  }
  async function batchTag() {
    const t = prompt('给选中的片段加标签（多个用空格分隔）');
    if (!t?.trim()) return;
    await api.setTags([...app.basket], t.split(/\s+/).filter(Boolean), []).catch((e) => app.toast(hint(e), 'error'));
    app.toast('已加标签', 'ok');
  }
  async function batchCopy() {
    const ids = [...app.basket];
    const d = await openDialog({ directory: true, title: '复制到…' });
    if (typeof d !== 'string') return;
    const plan = await api.planFiles(ids, 'copy', d);
    const ok = await app.confirm({ title: `复制 ${ids.length} 个文件`, body: `目标：${d}。同名文件自动编号，不覆盖。共 ${fmtBytes(plan.total_bytes)}。`, items: plan.items.map((i) => i.path), hidden: hiddenSel, ok: '复制' });
    if (!ok) return;
    const res = await api.applyFiles(plan);
    const bad = res.filter((r) => !r.ok);
    app.toast(bad.length ? `完成 ${res.length - bad.length}，失败 ${bad.length}：${bad[0].message}` : `已复制 ${res.length} 个文件`, bad.length ? 'error' : 'ok');
  }
  async function batchRecycle() {
    const ids = [...app.basket];
    const plan = await api.planFiles(ids, 'recycle');
    const ok = await app.confirm({ title: `把 ${ids.length} 个文件移到回收站`, body: '可在回收站还原。被工程引用的素材会被跳过。', items: plan.items.map((i) => i.path + (i.blocked ? `（${i.blocked}）` : '')), hidden: hiddenSel, ok: '移到回收站', danger: true });
    if (!ok) return;
    const res = await api.applyFiles(plan);
    const done = res.filter((r) => r.ok).map((r) => r.clip_id);
    app.basket = app.basket.filter((id) => !done.includes(id));
    const bad = res.filter((r) => !r.ok);
    app.toast(bad.length ? `已处理 ${done.length}，${bad.length} 项未处理：${bad[0].message}` : `已移到回收站 ${done.length} 个`, bad.length ? 'error' : 'ok');
  }
  async function enterMatch(c: ClipSummary) {
    if (!c.match_key) return;
    savedScroll = listEl?.scrollTop ?? 0;
    matchKey = c.match_key;
  }
  async function leaveMatch() {
    matchKey = null;
    await tick();
    setTimeout(() => listEl && (listEl.scrollTop = savedScroll), 50);
  }
  export function benchPlayer() {
    return player;
  }
  export function escape(): boolean {
    if (matchKey) { void leaveMatch(); return true; }
    if (app.narrow === 'narrow' && app.narrowShowPreview) { app.narrowShowPreview = false; player?.suspend(); return true; }
    return false;
  }
  $effect(() => { void api.setPref('ui.category', category); });
  $effect(() => { void api.setPref('ui.sort', sort); });
  $effect(() => { void api.setPref('ui.grid', String(grid)); });
  $effect(() => { void api.setPref('ui.autoplay', String(autoplay)); });
</script>

<div class={['lib', { narrow: app.narrow === 'narrow', mid: app.narrow === 'mid' }]}>
  <section class={['left panel', { hide: app.narrow === 'narrow' && app.narrowShowPreview }]} aria-label="素材列表">
    <div class="filters row wrap">
      {#if matchKey}
        <button class="quiet" onclick={leaveMatch}><Icon name="back" />返回列表</button>
        <span class="dim">同场素材 · 已临时移除其他筛选</span>
      {:else}
        <div class="row wrap cats" role="tablist" aria-label="分类">
          {#each CATS as [k, label]}
            <button role="tab" aria-selected={category === k} onclick={() => ((filterAt = performance.now()), (category = k))}>
              {label}<span class="cnt">{counts[k] ?? 0}</span>
            </button>
          {/each}
        </div>
      {/if}
      <div class="row grow" style="justify-content:flex-end">
        <select aria-label="时间范围" bind:value={days}>
          <option value={null}>全部时间</option><option value={1}>今天</option><option value={3}>最近 3 天</option><option value={7}>最近 7 天</option><option value={30}>最近 30 天</option>
        </select>
        <select aria-label="排序" bind:value={sort} onchange={() => (filterAt = performance.now())}>{#each SORTS as [k, l]}<option value={k}>{l}</option>{/each}</select>
        <button class="quiet" aria-label={grid ? '切换为紧凑列表' : '切换为卡片'} title={grid ? '紧凑列表' : '卡片'} onclick={() => (grid = !grid)}><Icon name={grid ? 'list' : 'grid'} /></button>
      </div>
    </div>
    <div class="dim sub row spread">
      <span>{total} 条{hiddenSel ? ` · 已选中 ${hiddenSel} 段被筛选隐藏` : ''}</span>
      {#if loading}<span>加载中…</span>{/if}
    </div>
    <div class="list scroll" bind:this={listEl} onscroll={onScroll} tabindex="0" role="listbox" aria-label="素材" onkeydown={listKey}>
      {#if items.length === 0 && !loading}
        <div class="empty col">
          {#if (app.boot?.sources.filter((s) => s.kind === 'clip_dir').length ?? 0) === 0}
            <h2>开始建立素材库</h2>
            <p class="dim">选择存放精彩瞬间的目录，或导入旧版 ValMoments 的收藏和设置。旧版的数据不会被改动。</p>
            <div class="row wrap">
              <button class="primary" onclick={chooseDir}><Icon name="folder" />选择录像目录</button>
              <button onclick={() => (app.page = 'settings')}>导入旧库</button>
              <button onclick={addVideo}><Icon name="plus" />添加视频</button>
            </div>
            {#each app.boot?.suggested_dirs ?? [] as d}
              <button class="quiet sugg" onclick={() => api.addSource(d).then(() => app.toast('已添加，正在扫描…', 'ok'))}>发现无畏时刻录像目录：<span class="ellipsis">{d}</span> · 添加</button>
            {/each}
          {:else}
            <p class="dim">没有符合条件的素材。</p>
          {/if}
        </div>
      {:else}
        <div style="height:{rows * rowH}px;position:relative">
          {#each visible as { c, i } (c.id)}
            {const r = $derived(Math.floor(i / cols))}
            {const col = $derived(i % cols)}
            {const picked = $derived(app.basket.indexOf(c.id))}
            <div class={['item', { card: grid, hl: app.highlight === c.id, offline: c.status === 'offline' }]}
              style="top:{r * rowH}px;left:calc({col} * 100% / {cols});width:calc(100% / {cols});height:{rowH}px"
              role="option" aria-selected={app.highlight === c.id} tabindex="-1"
              onclick={(e) => show(c, undefined, e)} ondblclick={() => show(c, true)} onkeydown={(e) => e.key === 'Enter' && show(c, true)}
              oncontextmenu={(e) => { e.preventDefault(); void show(c, true, e); }}>
              <div class="inner">
                <div class="thumb">
                  {#if c.status === 'ok' || c.status === 'recording'}<img loading="lazy" alt="" src={thumbUrl(c, grid ? 320 : 120)} onerror={(e) => ((e.target as HTMLImageElement).style.visibility = 'hidden')} />{/if}
                  {#if c.kills >= 3}<span class="pill kill k{c.kills}">{killLabel(c.kills)}{c.kills_manual ? '·手' : ''}</span>{:else if c.type_name}<span class="pill kill">{c.type_name}</span>{/if}
                  {#if c.duration_ms}<span class="dur mono">{fmtTime(c.duration_ms / 1000)}</span>{/if}
                  {#if c.status !== 'ok'}<span class="st">{({ offline: '离线', recording: '录制中', probe_failed: '无法读取', unsupported: '不支持' } as Record<string, string>)[c.status] ?? c.status}</span>{/if}
                </div>
                <div class="cap">
                  <b class="ellipsis">{c.agent || c.map ? [c.agent, c.map].filter(Boolean).join(' · ') : c.file_name}</b>
                  <small class="dim ellipsis">{c.agent || c.map ? fmtDate(c.time_ms) : fmtDate(c.time_ms) || '对局信息待补充'}{c.won === true ? ' · 胜' : c.won === false ? ' · 负' : ''}</small>
                </div>
                <button class={['quiet star', { on: c.favorite }]} aria-label={c.favorite ? '取消收藏' : '收藏'} aria-pressed={c.favorite} onclick={(e) => fav(c, e)}><Icon name="star" size={15} /></button>
                <button class={['pick', { on: picked >= 0 }]} aria-label={picked >= 0 ? `取消选择（第 ${picked + 1} 段）` : '加入选片'} aria-pressed={picked >= 0} onclick={(e) => pick(c, e)}>
                  {#if picked >= 0}{picked + 1}{:else}<Icon name="plus" size={14} />{/if}
                </button>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </section>

  <!-- 预览区内的快捷键（空格、←/→、I/O）在容器上统一处理；焦点在内部按钮或视频上时生效 -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <section class={['right panel', { hide: app.narrow === 'narrow' && !app.narrowShowPreview }]} aria-label="预览与截取" tabindex="-1" onkeydown={playerKey}>
    {#if app.narrow === 'narrow'}
      <button class="quiet" onclick={() => { app.narrowShowPreview = false; player?.suspend(); }}><Icon name="back" />返回素材</button>
    {/if}
    <div class="head row spread wrap">
      <div class="grow">
        {#if app.previewClip}
          {const c = $derived(app.previewClip)}
          <h2 class="ellipsis">{c.agent || c.map ? [c.agent, c.map].filter(Boolean).join(' · ') : c.file_name}</h2>
          <div class="dim ellipsis">
            {killLabel(c.kills) || c.type_name || '片段'}　{fmtDate(c.time_ms)}　{v ? `原片 ${v.width} × ${v.height}` : ''}
            {c.score ? `　${c.score}` : ''}{c.kda ? `　KDA ${c.kda}` : ''}{c.won === true ? '　胜' : c.won === false ? '　负' : ''}
            {#if !c.match_key}　<span class="warn">对局信息待补充</span>{/if}
          </div>
        {:else}
          <h2>预览</h2><div class="dim">单击左侧素材打开预览</div>
        {/if}
      </div>
      {#if app.previewClip?.match_key}<button class="quiet" onclick={() => app.previewClip && enterMatch(app.previewClip)}>同场素材</button>{/if}
    </div>
    <Preview bind:player aspect={app.aspect === 'stretch' ? [16, 9] : info ? [info.display_w, info.display_h] : [4, 3]} fit="stretch"
      overlay={snap.state === 'loading' ? '加载中…' : snap.state === 'error' ? (snap.error ?? '播放失败') : !app.previewId ? '选择一段素材开始' : ''} />
    {#if info?.note}<div class="warn small">{info.note}</div>{/if}
    <div class="ctrl row wrap">
      <button class="primary" aria-label={snap.state === 'playing' ? '暂停（空格）' : '播放（空格）'} disabled={!info} onclick={() => player?.togglePlay()}>
        <Icon name={snap.state === 'playing' ? 'pause' : 'play'} />{snap.state === 'playing' ? '暂停' : '播放'}
      </button>
      <button aria-label="上一帧（←）" title="上一帧（←）" disabled={!info} onclick={() => player?.step('prev')}><Icon name="left" /></button>
      <button aria-label="下一帧（→）" title="下一帧（→）" disabled={!info} onclick={() => player?.step('next')}><Icon name="next" /></button>
      <span class="mono dim">{fmtTime(snap.time, true)} / {fmtTime(dur)}</span>
      <span class="grow"></span>
      <button title="当前帧设为首帧（I）" disabled={!info} onclick={markIn}>I 首帧</button>
      <button title="当前帧设为末帧（O）" disabled={!info} onclick={markOut}>O 末帧</button>
      <button class="quiet" aria-label="截图" title="截图（同一秒多次截图不覆盖）" disabled={!info} onclick={capture}><Icon name="camera" /></button>
      <button class="quiet" aria-label="全屏" title="全屏（Esc 退出）" disabled={!info} onclick={() => player?.fullscreen()}><Icon name="expand" /></button>
    </div>
    <div class="ctrl row wrap small">
      <label class="row dim">音量<input type="range" min="0" max="100" bind:value={volume} aria-label="音量" style="width:90px" /></label>
      <label class="row dim">倍速<select bind:value={rate} aria-label="播放倍速（只影响预览）"><option value={0.25}>0.25×</option><option value={0.5}>0.5×</option><option value={1}>1×</option><option value={1.5}>1.5×</option><option value={2}>2×</option></select></label>
      <label class="row dim"><input type="checkbox" bind:checked={loop} />循环区间</label>
      <label class="row dim"><input type="checkbox" bind:checked={autoNext} />连播</label>
      <label class="row dim"><input type="checkbox" bind:checked={autoplay} />选中即播放</label>
      {#if info && (!info.direct_play || snap.state === 'error')}<button class="quiet" onclick={proxy}>生成预览代理</button>{/if}
    </div>
    <div class="trim col">
      <div class="row spread">
        <span class="row"><Icon name="cut" size={14} />保留区间</span>
        <span class="mono">{fmtTime(inSec, true)} – {fmtTime(outSec, true)} · {(outSec - inSec).toFixed(2)} 秒</span>
      </div>
      <RangeBar duration={dur} {inSec} {outSec} time={snap.time} onseek={(s) => player?.seek(s)} onrange={setRange} />
    </div>
    <div class="row wrap aspect">
      <div class="switch row" role="group" aria-label="画面比例">
        <button aria-pressed={app.aspect === 'original'} onclick={() => (app.aspect = 'original')}>原始 {info?.aspect_label ?? ''}</button>
        <button aria-pressed={app.aspect === 'stretch'} onclick={() => (app.aspect = 'stretch')}>拉伸 16:9</button>
      </div>
      {#if app.aspect === 'stretch'}
        <select aria-label="输出高度" bind:value={app.outHeight}><option value={720}>720p</option><option value={1080}>1080p</option><option value={1440}>1440p</option></select>
      {/if}
      <span class="output row dim" aria-live="polite"><Icon name="aspect" size={14} />{outSize}{v && app.aspect === 'stretch' && app.outHeight > v.height ? '（放大）' : ''}</span>
      <span class="grow"></span>
      <button class="primary" disabled={!info || !range} onclick={exportSingle}><Icon name="out" />导出这段</button>
    </div>
  </section>
</div>

<footer class="basket panel row" aria-label="选片篮">
  {#if app.basket.length}
    <div class="chips row grow scroll">
      {#each app.basket as id, i (id)}
        {const c = $derived(app.basketInfo[id])}
        <span class="chip row"><b>{i + 1}</b><span class="ellipsis">{c ? (c.agent ?? c.file_name) : id}</span>
          <button class="quiet x" aria-label="移出选片" onclick={() => (app.basket = app.basket.filter((x) => x !== id))}><Icon name="x" size={12} /></button></span>
      {/each}
    </div>
    <span class="dim mono">已选 {app.basket.length} 段 · 约 {fmtTime(basketDur)} · 源文件 {fmtBytes(basketSize)}</span>
    <details class="more">
      <summary>批量</summary>
      <div class="menu panel col">
        <button class="quiet" onclick={batchFav}>收藏</button>
        <button class="quiet" onclick={batchTag}>加标签…</button>
        <button class="quiet" onclick={batchCopy}>复制到…</button>
        <button class="quiet" onclick={batchRecycle}>移到回收站…</button>
        <button class="quiet" onclick={() => (app.basket = [])}>清空选片</button>
      </div>
    </details>
    <button onclick={ontemplates}><Icon name="wand" />套模板</button>
    <button class="primary" onclick={onworkbench}><Icon name="film" />制作集锦</button>
  {:else}
    <span class="dim grow">点卡片右下角的「+」把片段加入选片，按加入顺序制作集锦。Shift 连续选择。</span>
  {/if}
</footer>

<style>
  .lib { flex: 1; min-height: 0; display: grid; grid-template-columns: 41fr 59fr; gap: 10px; padding: 10px 10px 0; }
  .lib.narrow { grid-template-columns: 1fr; }
  .hide { display: none !important; }
  .left, .right { min-height: 0; display: flex; flex-direction: column; padding: 10px; gap: 8px; }
  .filters { gap: 6px; }
  .cats button { padding: 0 8px; min-height: 28px; font-size: 13px; }
  .cnt { font-size: 11px; opacity: .7; margin-left: 2px; }
  .mid .cats button { padding: 0 6px; }
  .mid .cnt { display: none; }
  .sub { font-size: 12px; }
  .list { flex: 1; min-height: 0; position: relative; outline: none; }
  .item { position: absolute; padding: 4px; }
  .inner { position: relative; height: 100%; border-radius: var(--radius); border: 1px solid transparent; display: flex; overflow: hidden; cursor: pointer; }
  .item.hl .inner { border-color: var(--accent); background: var(--hover); }
  .item:hover .inner { background: var(--hover); }
  .card .inner { flex-direction: column; }
  .thumb { position: relative; background: #000; flex: none; }
  .card .thumb { aspect-ratio: 16/9; width: 100%; }
  .item:not(.card) .thumb { width: 88px; height: 50px; border-radius: 6px; overflow: hidden; }
  .thumb img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .offline .thumb { opacity: .35; }
  .kill { position: absolute; left: 6px; top: 6px; background: #000a; color: #fff; }
  .k3 { color: var(--k3); } .k4 { color: var(--k4); } .k5 { color: var(--k5); }
  .dur { position: absolute; right: 6px; bottom: 6px; background: #000a; color: #fff; font-size: 12px; padding: 0 6px; border-radius: 4px; }
  .st { position: absolute; left: 6px; bottom: 6px; background: var(--warn); color: #000; font-size: 11px; padding: 0 6px; border-radius: 4px; }
  .cap { padding: 6px 70px 6px 8px; display: flex; flex-direction: column; min-width: 0; justify-content: center; }
  .cap b { font-size: 14px; } .cap small { font-size: 12px; }
  .star { position: absolute; right: 38px; bottom: 6px; min-height: 28px; width: 28px; padding: 0; justify-content: center; color: var(--dim); }
  .star.on { color: var(--k5); }
  .pick { position: absolute; right: 6px; bottom: 6px; min-height: 28px; width: 28px; padding: 0; justify-content: center; border-radius: 50%; }
  .pick.on { background: var(--accent); color: #fff; border-color: var(--accent); font-weight: 700; }
  .empty { padding: 30px 20px; gap: 12px; }
  .empty p { margin: 0; }
  .sugg { justify-content: flex-start; max-width: 100%; }
  .head h2 { font-size: 16px; }
  .ctrl, .aspect { gap: 6px; }
  .small { font-size: 12px; }
  .switch button { border-radius: 0; }
  .switch button:first-child { border-radius: var(--radius) 0 0 var(--radius); }
  .switch button:last-child { border-radius: 0 var(--radius) var(--radius) 0; }
  .basket { margin: 10px; padding: 8px 10px; min-height: 52px; gap: 10px; flex: none; }
  .chips { gap: 6px; overflow-x: auto; }
  .chip { background: var(--hover); border-radius: 99px; padding: 0 4px 0 10px; gap: 4px; max-width: 160px; flex: none; }
  .chip .x { min-height: 22px; padding: 0 4px; }
  .more { position: relative; }
  .more summary { list-style: none; cursor: pointer; padding: 6px 12px; border: 1px solid var(--line); border-radius: var(--radius); }
  .menu { position: absolute; bottom: 40px; right: 0; padding: 6px; z-index: 20; min-width: 140px; }
  @media (max-width: 860px) { .cap { padding-right: 64px; } }
</style>
