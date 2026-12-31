<script lang="ts">
  // 时间线工作台：左 23% 素材、中 54% 成片预览、右 23% 属性；底部单视频轨 + 原声波形。拖排、拆分、替换、锁定、撤销/重做、另存。
  import { untrack } from 'svelte';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { api, hint, thumbUrl } from '../lib/api';
  import { app, settleProject } from '../lib/state.svelte';
  import type { Segment, MediaRef } from '../lib/types';
  import { fmtTime, ptsToSec, big } from '../lib/pts';
  import Icon from '../components/Icon.svelte';
  import Preview from '../components/Preview.svelte';
  import Waveform from '../components/Waveform.svelte';
  import { IDLE, type Player, type PlayerSnapshot } from '../lib/player';

  let { onexport }: { onexport: (req: Record<string, unknown>) => void } = $props();

  let player = $state<Player>();
  let snap = $state.raw<PlayerSnapshot>(IDLE);
  /** 选中的片段（属性、Delete、I/O 的对象）。与正在显示的片段分开：离线段可以被选中但不能播放 */
  let selectedId = $state<string | null>(null);
  /** 画面正在显示的片段；只有可播放的选中段才会显示，I/O 与拆分要求两者一致 */
  let shownId = $state<string | null>(null);
  /** 选择代数：任何选中变化都 +1，等待中的帧定位结果据此丢弃 */
  let selGen = 0;
  let dragId: string | null = null;
  let busy = $state(false);
  /** 时间线终止点（成片秒数）：接缝短预览到此即停；null 表示播到最后一段出点 */
  let stopTimeline: number | null = null;
  const pv = $derived(app.project);
  const proj = $derived(pv?.project);

  function media(s: Segment): MediaRef | undefined {
    return proj?.media.find((m) => m.id === s.media_id);
  }
  function segSec(s: Segment) {
    const m = media(s)!;
    return ptsToSec(big(s.out_pts) - big(s.in_pts), m.time_base, 0);
  }
  const starts = $derived.by(() => {
    let t = 0;
    return (proj?.timeline ?? []).map((s) => { const a = t; t += segSec(s); return a; });
  });
  const total = $derived(pv?.total_sec ?? 0);
  const playIdx = $derived(proj && shownId ? proj.timeline.findIndex((s) => s.id === shownId) : -1);
  const selSeg = $derived(proj && selectedId ? (proj.timeline.find((s) => s.id === selectedId) ?? null) : null);
  const sel = $derived(selSeg?.id ?? null);
  function unplayable(s: Segment): string | null {
    const m = media(s);
    if (!m) return '素材缺失';
    if (pv?.offline.includes(m.id)) return '素材离线';
    if (pv?.changed.includes(m.id)) return '素材已被替换或内容已更新';
    if (!m.clip_id) return '素材不在素材库里';
    return null;
  }
  const selBlocked = $derived(selSeg ? unplayable(selSeg) : null);
  /** 画面确实是选中段的素材（同一片段、同一素材 ID、同一媒体版本、会话已就绪） */
  const inSync = $derived.by(() => {
    if (!selSeg || selBlocked || shownId !== selSeg.id || !snap.info) return false;
    const m = media(selSeg);
    return !!m && m.clip_id === snap.info.clip_id && (m.media_version == null || m.media_version === snap.info.media_version);
  });

  $effect(() => {
    if (!player) return;
    const off = player.on((st) => (snap = st));
    return () => off();
  });
  // 片段被移除（撤销、删除、替换后 ID 变化）→ 停播并清除选择，避免对已不存在的片段操作
  $effect(() => {
    if (shownId && proj && !proj.timeline.some((s) => s.id === shownId)) {
      untrack(() => { shownId = null; selGen++; player?.suspend(); });
    }
    if (selectedId && proj && !proj.timeline.some((s) => s.id === selectedId)) {
      untrack(() => { selectedId = null; selGen++; });
    }
  });
  // 换了工程：选择与画面都清空
  let lastPid: string | undefined;
  $effect(() => {
    const id = pv?.id;
    if (id !== lastPid) {
      lastPid = id;
      untrack(() => { selectedId = null; shownId = null; selGen++; player?.suspend(); });
    }
  });
  // 选中段变得可播放（重新连接成功）→ 立即显示它；变得不可播放 → 停播
  $effect(() => {
    const s = selSeg, b = selBlocked;
    untrack(() => {
      if (!s) return;
      if (b && shownId === s.id) { shownId = null; selGen++; player?.suspend(); }
      else if (!b && shownId !== s.id && proj) { const i = proj.timeline.findIndex((x) => x.id === s.id); if (i >= 0) void show(i, 0, false); }
    });
  });

  /** 只读（草稿未能移到安全位置）：一切原位写入都由后端拒绝；界面同样禁用并显示同一原因 */
  const ro = $derived(!!pv?.read_only);
  const roMsg = $derived(pv?.read_only_reason ?? '工程只读：磁盘上的草稿没能移到安全位置，原位保存会覆盖它。可以重试归档，或另存为新工程');
  /** 时间线用到、来源未核对的素材 */
  const unverified = $derived(pv ? (pv.unverified ?? []).concat(pv.project.media.filter((m) => !m.clip_id && !m.ident && pv!.project.timeline.some((s) => s.media_id === m.id)).map((m) => m.id)).filter((x, i, a) => a.indexOf(x) === i) : []);
  function blockedByRo(): boolean { if (ro) { app.toast(roMsg, 'error'); return true; } return false; }
  async function edit(e: Record<string, unknown>) {
    if (!pv || blockedByRo()) return;
    busy = true;
    try {
      app.project = await api.applyEdit(pv.id, pv.revision, e);
    } catch (er: any) {
      if (er?.code === 'STALE_REVISION') app.project = await api.getProject(pv.id);
      app.toast(hint(er), 'error');
    } finally {
      busy = false;
    }
  }
  async function undo() { if (blockedByRo()) return; if (pv?.can_undo) app.project = await api.undo(pv.id, pv.revision).catch((e) => (app.toast(hint(e), 'error'), pv)); }
  async function redo() { if (blockedByRo()) return; if (pv?.can_redo) app.project = await api.redo(pv.id, pv.revision).catch((e) => (app.toast(hint(e), 'error'), pv)); }

  async function save() {
    if (!pv || blockedByRo()) return;
    // 草稿对不上原文件：不保存回原位置（后端同样拒绝），只提供另存为新工程
    if (pv.conflict) { app.toast(pv.conflict, 'error'); return; }
    const rev = pv.revision;
    try {
      app.project = await api.saveProject(pv.id, undefined, rev);
      if (!app.project.dirty) app.toast('已保存', 'ok');
    } catch (e: any) {
      app.toast(hint(e), 'error');
      if (e?.code === 'SAVE_CONFLICT') app.project = await api.getProject(pv.id).catch(() => pv);
      // 第七轮 W3：登记失败且文件未还原 → 刷新以显示真实状态与「重试保存 / 另存为新工程」
      if (e?.code === 'SAVE_NOT_RESTORED') app.project = await api.getProject(pv.id).catch(() => pv);
      if (e?.code === 'STALE_REVISION') app.project = await api.getProject(pv.id).catch(() => pv);
    }
  }
  /** 第七轮 W1：来源不可靠的草稿——先恢复为只能另存的副本，再直接另存（原工程与草稿都保留） */
  async function restoreAsCopy() {
    if (!pv) return;
    await recovery('restore');
    if (app.project?.conflict) await saveAs();
  }
  async function saveAs() {
    if (!pv) return;
    const name = prompt('另存为（原工程保持不变）', (proj?.name ?? '集锦') + ' 副本');
    if (!name) return;
    app.project = await api.saveProjectAs(pv.id, name).catch((e) => (app.toast(hint(e), 'error'), pv));
  }
  async function openFile() {
    const f = await openDialog({ title: '打开工程', filters: [{ name: 'ValMoments 工程', extensions: ['vmproj'] }] });
    if (typeof f !== 'string') return;
    if (!(await settleProject('打开其他工程'))) return;
    const v = await api.openProject(f).catch((e) => (app.toast(hint(e), 'error'), null));
    if (v) { app.project = v; selectedId = null; shownId = null; selGen++; player?.suspend(); }
  }
  async function recovery(action: 'restore' | 'discard' | 'later' | 'retry_archive') {
    if (!pv) return;
    if (action === 'discard' && !(await app.confirm({ title: '保留原版', body: '将删除这份较新的草稿，工程文件保持不变。此操作不能撤销。', ok: '删除草稿' }))) return;
    // 当前有未保存内容或撤销记录：恢复前先确认；后端会先把当前编辑另存为一份待恢复的草稿，再恢复（只打开列表或取消都不写文件）
    if (action === 'restore' && (pv.dirty || pv.can_undo) &&
      !(await app.confirm({ title: '恢复草稿', body: '恢复会替换当前编辑。当前编辑会先另存在「待恢复的草稿」里，可以随时找回。', ok: '另存当前并恢复' }))) return;
    const v = await api.resolveRecovery(pv.id, action, pv.revision).catch((e) => (app.toast(hint(e), 'error'), null));
    if (v) {
      app.project = v;
      if (action === 'restore' && v.saved_current) app.toast('已恢复草稿；恢复前的编辑已另存在「待恢复的草稿」里');
      else if (action === 'retry_archive') app.toast(v.read_only ? roMsg : '草稿已移到安全位置，可以继续编辑', v.read_only ? 'error' : 'ok');
    }
    void loadPending();
  }
  /** 待恢复的草稿（「稍后处理」后仍可在这里再次进入） */
  let pending = $state<import('../lib/types').Recoverable[]>([]);
  async function loadPending() {
    pending = await api.listRecoverable().catch(() => []);
  }
  $effect(() => { void pv?.id; untrack(() => void loadPending()); });
  async function enterPending(r: import('../lib/types').Recoverable) {
    if (pv && r.id !== pv.id && !(await settleProject('打开草稿'))) return;
    const v = await (r.pending && r.key ? api.reopenPending(r.key) : api.openAutosave(r.id)).catch((e) => (app.toast(hint(e), 'error'), null));
    if (v) app.project = v;
  }

  // ---------------- 预览：按片段顺序连续播放；每段到排他出点即停或接下一段
  function segEnd(i: number): number {
    const s = proj!.timeline[i];
    const m = media(s)!;
    let end = ptsToSec(s.out_pts, m.time_base, m.start_pts);
    if (stopTimeline != null && starts[i] + segSec(s) > stopTimeline) end = ptsToSec(s.in_pts, m.time_base, m.start_pts) + (stopTimeline - starts[i]);
    return end;
  }
  /** 选择第 i 段：先更新选择、作废等待中的帧定位、停掉旧画面，再看能不能播放 */
  function select(i: number) {
    const s = proj?.timeline[i];
    if (!s) return;
    if (selectedId === s.id && (shownId === s.id || unplayable(s))) return;
    selectedId = s.id;
    selGen++;
    stopTimeline = null;
    if (unplayable(s)) {
      if (shownId) { shownId = null; player?.suspend(); }
      return;
    }
    void show(i, 0, false);
  }
  /** 显示第 i 段（同时选中它）：play=false 时停在 offset 处。不可播放的段只选中、不显示 */
  async function show(i: number, offset = 0, play = false) {
    const s = proj?.timeline[i];
    if (!s) return;
    const m = media(s)!;
    selectedId = s.id;
    const why = unplayable(s);
    if (why) {
      selGen++;
      if (shownId) { shownId = null; player?.suspend(); }
      if (play) app.toast(`${why}，先重新连接`, 'error');
      return;
    }
    shownId = s.id;
    selGen++;
    const at = ptsToSec(s.in_pts, m.time_base, m.start_pts) + offset;
    const ok = await player?.open(m.clip_id!, { play, at });
    if (!ok || shownId !== s.id || selectedId !== s.id) return;
    player!.setEnd(segEnd(i), () => onSegEnd(s.id));
  }
  function onSegEnd(id: string) {
    const i = proj?.timeline.findIndex((s) => s.id === id) ?? -1;
    if (i < 0 || shownId !== id) return;
    const reachedStop = stopTimeline != null && starts[i] + segSec(proj!.timeline[i]) >= stopTimeline - 1e-6;
    if (reachedStop || i + 1 >= proj!.timeline.length) {
      stopTimeline = null; // 到终点：停在最后一帧，不越界、不继续发声
      return;
    }
    void show(i + 1, 0, true);
  }
  function playFrom(i: number, offset = 0) {
    stopTimeline = null;
    void show(i, offset, true);
  }
  function togglePlay() {
    if (playIdx < 0) {
      const i = selSeg ? proj!.timeline.indexOf(selSeg) : 0;
      return playFrom(Math.max(0, i));
    }
    if (snap.state === 'ended') return playFrom(playIdx); // 播完再按播放：从该段开头重播
    if (!snap.info) return;
    if (snap.state === 'playing') player?.pause();
    else {
      player?.setEnd(segEnd(playIdx), () => onSegEnd(proj!.timeline[playIdx].id));
      player?.play();
    }
  }
  const head = $derived.by(() => {
    const s = proj?.timeline[playIdx];
    if (!s) return 0;
    const m = media(s)!;
    return starts[playIdx] + Math.min(segSec(s), Math.max(0, snap.time - ptsToSec(s.in_pts, m.time_base, m.start_pts)));
  });
  function seekTimeline(e: MouseEvent, el: HTMLElement) {
    const r = el.getBoundingClientRect();
    const t = ((e.clientX - r.left) / r.width) * total;
    const i = starts.findIndex((a, k) => t >= a && t < a + segSec(proj!.timeline[k]));
    if (i >= 0) playFrom(i, t - starts[i]);
  }
  /** 接缝短预览：前一段最后 1 秒到后一段开头 1 秒，到点即停 */
  function seam(i: number) {
    if (i <= 0) return;
    const prev = proj!.timeline[i - 1];
    stopTimeline = starts[i] + Math.min(1, segSec(proj!.timeline[i]));
    void show(i - 1, Math.max(0, segSec(prev) - 1), true);
  }

  // ---------------- 编辑操作（只作用于选中且正在显示的那段）
  function guardSync(): boolean {
    if (!selSeg) return false;
    if (!inSync) {
      app.toast('画面还没切到选中的片段，请稍候再试', 'info');
      return false;
    }
    return true;
  }
  function split() {
    const s = selSeg;
    if (!s || !guardSync() || !player) return;
    const at = big(player.currentPts());
    if (at <= big(s.in_pts) || at >= big(s.out_pts)) return app.toast('播放头需要在所选片段内部', 'error');
    void edit({ op: 'split', segment_id: s.id, at_pts: at.toString(), new_id: `${s.id}-${Date.now().toString(36)}` });
  }
  async function markIO(which: 'in' | 'out') {
    const s = selSeg;
    if (!s || !pv || !guardSync()) return;
    const m = media(s)!;
    const token = { gen: selGen, seg: s.id, rev: pv.revision, clip: m.clip_id };
    const fr = await player?.markAt();
    // 等待期间选中段、工程修订或会话变化 → 丢弃；结果必须来自该段的素材
    if (!fr || token.gen !== selGen || shownId !== token.seg || selectedId !== token.seg || app.project?.revision !== token.rev || fr.clip_id !== token.clip) return;
    const cur = app.project.project.timeline.find((x) => x.id === token.seg);
    if (!cur) return;
    const ip = which === 'in' ? fr.start_pts : String(cur.in_pts);
    const op = which === 'out' ? fr.end_pts : String(cur.out_pts);
    if (BigInt(op) <= BigInt(ip)) return app.toast('区间至少一帧', 'error');
    await edit({ op: 'set_range', segment_id: token.seg, in_pts: ip, out_pts: op });
    if (shownId === token.seg && playIdx >= 0) player?.setEnd(segEnd(playIdx), () => onSegEnd(token.seg));
  }
  function drop(target: string) {
    if (!dragId || !proj || dragId === target) return;
    const order = proj.timeline.map((s) => s.id).filter((x) => x !== dragId);
    order.splice(order.indexOf(target), 0, dragId);
    dragId = null;
    void edit({ op: 'reorder', order });
  }
  async function addBasket() {
    if (!pv || !app.basket.length) return;
    const items = app.basket.map((id) => ({ clip_id: id, in_pts: app.ranges[id]?.in, out_pts: app.ranges[id]?.out }));
    app.project = await api.addToProject(pv.id, pv.revision, items).catch((e) => (app.toast(hint(e), 'error'), pv));
  }
  async function replaceWithPreview() {
    const s = selSeg;
    const c = app.previewClip;
    if (!s || !c || !pv) return app.toast('先在素材库预览要替换成的片段', 'info');
    if (busy) return;
    // 一次后端编辑：校验一次修订号、原子替换、一条撤销记录；失败时工程保持原样
    const r = app.ranges[c.id];
    busy = true;
    try {
      app.project = await api.replaceSegment(pv.id, pv.revision, s.id, { clip_id: c.id, in_pts: r?.in, out_pts: r?.out });
    } catch (e: any) {
      if (e?.code === 'STALE_REVISION') app.project = await api.getProject(pv.id).catch(() => pv);
      app.toast(hint(e), 'error');
    } finally {
      busy = false;
    }
    if (shownId === s.id) { selGen++; player?.suspend(); shownId = null; }
  }
  /** 重连：只登记选中的这一个文件（不扫描它所在的目录）。素材库里同路径记录的是另一个文件 → 先确认再用磁盘上的文件。
   *  后端没返回可播放的素材 ID 时不算成功：不提示成功，按钮保留，可以再试或重新选择。 */
  async function reconnect(mediaId: string, knownPath?: string) {
    if (!pv || blockedByRo()) return;
    const f = knownPath ?? (await openDialog({ title: '重新连接素材', filters: [{ name: '视频', extensions: ['mp4', 'mov', 'mkv'] }] }));
    if (typeof f !== 'string') return;
    let force = false;
    let token: string | null = null;
    for (let attempt = 0; attempt < 4; attempt++) {
      // 高风险时后端核对所选文件的完整内容：超过 300 ms 显示进度与「取消核对」
      const timer = setTimeout(() => void pollCheck(), 300);
      try {
        const v = await api.reconnectMedia(pv.id, pv.revision, mediaId, f, force, token).finally(() => { clearTimeout(timer); checking = null; });
        app.project = v;
        const m = v.project.media.find((x) => x.id === mediaId);
        if (!m?.clip_id) { app.toast('素材还没登记到素材库，暂时不能预览或导出；可以再点「登记并重连」或重新选择', 'error'); return; }
        app.toast('已重新连接');
        const i = v.project.timeline.findIndex((x) => x.id === selectedId);
        if (i >= 0 && v.project.timeline[i].media_id === mediaId) { shownId = null; select(i); }
        return;
      } catch (e: any) {
        // 第七轮 W5：规格不符同样只认后端给出的一次性凭据（force 不再有效力）
        if (e?.code === 'RECONNECT_MISMATCH' && e?.details?.confirm_token && (await app.confirm({ title: '素材不一致', body: e.message + '。仍要使用这个文件吗？', ok: '仍然使用' }))) { force = true; token = e.details.confirm_token; continue; }
        if (e?.code === 'CANCELLED') { app.toast(e.message, 'info'); return; }
        // 每次都按后端最新给出的差异确认；凭据只对这一次展示的候选文件有效（文件再变会重新询问）
        if (e?.code === 'RECONNECT_STALE' && e?.details?.confirm_token && (await app.confirm({ title: '素材库记录不一致', body: e.message, ok: '使用磁盘上的文件' }))) { token = e.details.confirm_token; continue; }
        if (!['RECONNECT_MISMATCH', 'RECONNECT_STALE'].includes(e?.code)) app.toast(hint(e), 'error');
        return;
      }
    }
  }
  /** 完整内容核对进度（重连等待期间） */
  let checking = $state<{ done: number; total: number } | null>(null);
  async function pollCheck() {
    checking = { done: 0, total: 0 };
    while (checking) {
      const r = await api.reconnectCheckProgress().catch(() => null);
      if (!checking) break;
      if (r) checking = { done: r[0], total: r[1] };
      await new Promise((res) => setTimeout(res, 200));
    }
  }
  /** 从时间线移除当前选中的片段（只影响这份工程，不删本地文件）。没有合法对象就不发命令 */
  function removeSelected() {
    const s = selSeg;
    if (!s || !pv || s.locked) return;
    if (!pv.project.timeline.some((x) => x.id === s.id)) return;
    void edit({ op: 'remove', segment_id: s.id });
  }
  function moveSel(d: number) {
    if (!proj?.timeline.length) return;
    const cur = selSeg ? proj.timeline.indexOf(selSeg) : -1;
    const i = Math.min(proj.timeline.length - 1, Math.max(0, cur < 0 ? 0 : cur + d));
    select(i);
    (document.querySelectorAll('.segs .seg')[i] as HTMLElement | undefined)?.focus();
  }
  export function key(e: KeyboardEvent): boolean {
    const t = e.target as HTMLElement;
    // 文本框、下拉框、弹窗里的按键交给控件
    if (t.closest('input,select,textarea,[contenteditable],[role=dialog],[role=alertdialog],dialog')) return false;
    if (document.querySelector('[role=dialog],[role=alertdialog],dialog[open]')) return false;
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z') { e.preventDefault(); void (e.shiftKey ? redo() : undo()); return true; }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'y') { e.preventDefault(); void redo(); return true; }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') { e.preventDefault(); void save(); return true; }
    if (e.key === 'Delete') { e.preventDefault(); removeSelected(); return true; } // 只从时间线移除，原片不变
    if (e.key === 'ArrowDown') { e.preventDefault(); moveSel(1); return true; }
    if (e.key === 'ArrowUp') { e.preventDefault(); moveSel(-1); return true; }
    if (e.key === ' ') { e.preventDefault(); togglePlay(); return true; }
    if (e.key === 'ArrowRight') { e.preventDefault(); if (inSync) void player?.step('next'); return true; }
    if (e.key === 'ArrowLeft') { e.preventDefault(); if (inSync) void player?.step('prev'); return true; }
    if (e.key.toLowerCase() === 'i' && !selSeg?.locked && inSync) { void markIO('in'); return true; }
    if (e.key.toLowerCase() === 'o' && !selSeg?.locked && inSync) { void markIO('out'); return true; }
    return false;
  }
  const canvasAspect = $derived<[number, number]>(proj ? [proj.output.width, proj.output.height] : [16, 9]);
</script>

{#if !pv || !proj}
  <div class="emptyw panel col">
    <h2>还没有打开的工程</h2>
    <p class="dim">在素材库勾选几段片段后点「制作集锦」，或打开已保存的工程。</p>
    <div class="row"><button class="primary" onclick={() => (app.page = 'library')}>去素材库</button><button onclick={openFile}>打开工程…</button></div>
    {#if pending.length}
      <h3>待恢复的草稿</h3>
      {#each pending as r (r.key ?? r.id)}
        <div class="row pend"><span class="grow ellipsis">{r.name ?? '集锦'}（{r.segments} 段）{r.readable === false ? ' · 无法读取' : ''}</span><button disabled={r.readable === false} onclick={() => enterPending(r)}>打开</button></div>
      {/each}
    {/if}
  </div>
{:else}
  <div class={['wb', { narrow: app.narrow === 'narrow' }]}>
    <section class="mats panel col" aria-label="素材">
      <h3>选片篮</h3>
      <div class="scroll col grow">
        {#each app.basket as id}
          {const c = $derived(app.basketInfo[id])}
          {#if c}<div class="mat row"><img alt="" src={thumbUrl(c, 120)} /><span class="ellipsis grow">{c.agent ?? c.file_name}</span></div>{/if}
        {/each}
      </div>
      <button disabled={!app.basket.length || pv.read_only} onclick={addBasket}><Icon name="plus" />加到时间线末尾</button>
      <button class="quiet" onclick={openFile}>打开工程…</button>
      {#if pending.length}
        <h3>待恢复的草稿</h3>
        {#each pending as r (r.key ?? r.id)}
          <button class="quiet pend" disabled={r.readable === false} onclick={() => enterPending(r)}>{r.name ?? '集锦'}（{r.segments} 段）{r.readable === false ? ' · 无法读取' : ''}</button>
        {/each}
      {/if}
    </section>
    <section class="center panel col" aria-label="成片预览" tabindex="-1">
      <div class="row spread">
        <h2 class="ellipsis">{proj.name ?? '集锦'}{pv.dirty ? ' *' : ''}</h2>
        <div class="row">
          <button class="quiet" aria-label="撤销（Ctrl+Z）" title="撤销（Ctrl+Z）" disabled={!pv.can_undo || ro} onclick={undo}><Icon name="undo" /></button>
          <button class="quiet" aria-label="重做（Ctrl+Y）" title="重做（Ctrl+Y）" disabled={!pv.can_redo || ro} onclick={redo}><Icon name="redo" /></button>
          <button disabled={ro || !!pv.conflict} title={ro ? roMsg : pv.conflict ?? '保存（Ctrl+S）'} onclick={save}><Icon name="save" />保存</button>
          <button onclick={saveAs}>另存为</button>
          <button class="primary" disabled={!!pv.plan_error || pv.offline.length > 0 || pv.changed.length > 0 || unverified.length > 0} title={pv.offline.length || pv.changed.length ? '有离线或已被替换的素材，先重新连接' : unverified.length ? '有素材来源还没核对，先确认来源' : pv.plan_error ?? ''} onclick={() => onexport({ project_id: pv.id })}><Icon name="out" />导出</button>
        </div>
      </div>
      {#if ro}
        <div class="err small row wrap" role="alert">{roMsg}<button onclick={() => recovery('retry_archive')}>重试归档</button><button onclick={saveAs}>另存为新工程</button></div>
      {/if}
      {#if pv.conflict && !ro}
        <div class="err small row wrap" role="alert" data-testid="conflict">{pv.conflict}<button onclick={saveAs}>另存为新工程</button></div>
      {/if}
      {#if pv.save_issue}
        <div class="err small row wrap" role="alert" data-testid="save-issue">{pv.save_issue}<button onclick={save}>重试保存</button><button onclick={saveAs}>另存为新工程</button></div>
      {/if}
      {#if checking}
        <div class="warn small row wrap" data-testid="checking">正在核对所选文件的完整内容{checking.total ? `（${Math.floor((checking.done * 100) / checking.total)}%）` : '…'}<button class="quiet" onclick={() => api.cancelReconnectCheck()}>取消核对</button></div>
      {/if}
      {#if pv.recovery && !ro}
        {#if pv.recovery.error}
          <div class="err small row wrap">{pv.recovery.error}<button class="quiet" onclick={() => recovery('later')}>知道了</button></div>
        {:else if pv.recovery.source_conflict}
          <div class="warn small row wrap" data-testid="source-conflict">{pv.recovery.source_conflict}。这份草稿（{pv.recovery.segments} 段）没有可靠的来源，不会保存回原位置。
            <button onclick={() => recovery('later')}>保留当前版</button><button onclick={() => recovery('restore')}>查看草稿</button><button onclick={restoreAsCopy}>另存副本</button></div>
        {:else}
          <div class="warn small row wrap">发现比工程文件更新的自动保存草稿（{pv.recovery.segments} 段），已另存在安全位置。
            <button onclick={() => recovery('restore')}>恢复草稿</button><button onclick={() => recovery('discard')}>保留原版</button><button class="quiet" onclick={() => recovery('later')}>稍后处理</button></div>
        {/if}
      {/if}
      {#if pv.autosave_error}<div class="err small">{pv.autosave_error}。请尽快手动保存。</div>{/if}
      <Preview bind:player aspect={canvasAspect} fit={proj.timeline[playIdx]?.fit ?? 'stretch'} overlay={playIdx < 0 ? '点时间线或「播放」预览成片' : snap.state === 'error' ? (snap.error ?? '播放失败') : ''} />
      <div class="row">
        <button class="primary" aria-label={snap.state === 'playing' ? '暂停' : '播放'} onclick={togglePlay}><Icon name={snap.state === 'playing' ? 'pause' : 'play'} />{snap.state === 'playing' ? '暂停' : '播放'}</button>
        <span class="mono dim">{fmtTime(head, true)} / {fmtTime(total, true)}</span>
        <span class="grow"></span>
        <span class="dim small">{proj.output.width}×{proj.output.height} · {proj.output.fps[0] / proj.output.fps[1]} fps{pv.upscaled ? ' · 含放大' : ''}</span>
      </div>
      {#if pv.plan_error}<div class="err small">{pv.plan_error}</div>{/if}
      {#if pv.offline.length}<div class="warn small">有 {pv.offline.length} 段素材离线，位置和时长已保留，重新连接后才能导出。</div>{/if}
      {#if pv.changed.length}<div class="warn small">有 {pv.changed.length} 段素材在库里已被替换或内容已更新，重新连接核对后才能导出。</div>{/if}
      {#if unverified.length}
        <div class="warn small col">有 {unverified.length} 份素材的来源还没核对，确认是原来那份文件后才能导出：
          {#each unverified as mid (mid)}
            {const um = $derived(pv.project.media.find((x) => x.id === mid))}
            {#if um}<div class="row"><span class="grow ellipsis" title={um.path}>{um.path.split(/[\\/]/).pop()}</span><button disabled={ro} onclick={() => reconnect(um.id, um.path)}>确认来源</button><button disabled={ro} onclick={() => reconnect(um.id)}>重新选择…</button></div>{/if}
          {/each}
        </div>
      {/if}
    </section>
    <section class="props panel col" aria-label="属性">
      <h3>片段属性</h3>
      {#if selSeg}
        {const m = $derived(media(selSeg)!)}
        <div class="dim small ellipsis" title={m.path}>{m.path.split(/[\\/]/).pop()}</div>
        <div class="mono">{fmtTime(ptsToSec(selSeg.in_pts, m.time_base, m.start_pts), true)} – {fmtTime(ptsToSec(selSeg.out_pts, m.time_base, m.start_pts), true)}（{segSec(selSeg).toFixed(2)} 秒）</div>
        <div class="row wrap">
          <button disabled={selSeg.locked || !inSync || ro} onclick={() => markIO('in')}>I 设首帧</button>
          <button disabled={selSeg.locked || !inSync || ro} onclick={() => markIO('out')}>O 设末帧</button>
        </div>
        {#if selBlocked}<p class="warn small">{selBlocked}：位置和时长已保留，重新连接后才能预览、调整和导出。</p>
        {:else if !inSync}<p class="dim small">正在把画面切到这一段…</p>{/if}
        <label class="col">画幅
          <select disabled={selSeg.locked || ro} value={selSeg.fit} onchange={(e) => edit({ op: 'set_fit', segment_id: selSeg!.id, fit: (e.target as HTMLSelectElement).value })}>
            <option value="stretch">游戏拉伸（填满）</option><option value="contain">等比（补黑边）</option><option value="cover">等比裁切</option>
          </select>
        </label>
        <div class="row wrap">
          <button disabled={ro} onclick={() => edit({ op: 'set_locked', segment_id: selSeg!.id, locked: !selSeg!.locked })}><Icon name={selSeg.locked ? 'unlock' : 'lock'} />{selSeg.locked ? '解锁' : '锁定'}</button>
          <button disabled={selSeg.locked || !inSync || ro} onclick={split}><Icon name="split" />在播放头拆分</button>
          <button disabled={selSeg.locked || busy || ro} onclick={replaceWithPreview}>替换为预览片段</button>
          <button disabled={selSeg.locked || ro} onclick={removeSelected}><Icon name="trash" />从时间线移除</button>
          {#if pv.offline.includes(m.id) || pv.changed.includes(m.id)}<button class="primary" disabled={ro} onclick={() => reconnect(m.id)}>重新连接…</button>
          {:else if !m.clip_id}<button class="primary" disabled={ro} onclick={() => reconnect(m.id, m.path)}>登记并重连</button><button disabled={ro} onclick={() => reconnect(m.id)}>重新选择…</button>{/if}
        </div>
        <p class="dim small">从时间线移除只影响这份工程，不删除本地文件。</p>
      {:else}
        <p class="dim">在时间线上选择一个片段。</p>
      {/if}
    </section>
  </div>
  <section class="track panel" aria-label="时间线">
    <div class="ruler" role="presentation" onclick={(e) => seekTimeline(e, e.currentTarget as HTMLElement)}>
      <div class="playhead" style="left:{total ? (head / total) * 100 : 0}%"></div>
    </div>
    <div class="segs row" role="listbox" aria-label="时间线片段">
      {#each proj.timeline as s, i (s.id)}
        {const m = $derived(media(s))}
        <div class={['seg', { sel: sel === s.id, locked: s.locked, off: m && (pv.offline.includes(m.id) || pv.changed.includes(m.id)) }]} role="option" aria-selected={sel === s.id} tabindex="0"
          style="flex:{segSec(s)} 0 0" draggable={!s.locked}
          ondragstart={() => (dragId = s.id)} ondragover={(e) => e.preventDefault()} ondrop={() => drop(s.id)}
          onclick={() => select(i)} ondblclick={() => playFrom(i)} onkeydown={(e) => e.key === 'Enter' && playFrom(i)}
          aria-label="第 {i + 1} 段，{segSec(s).toFixed(1)} 秒{s.locked ? '，已锁定' : ''}{unplayable(s) ? '，' + unplayable(s) : ''}">
          <div class="segtop row"><b>{i + 1}</b><span class="ellipsis">{m?.path.split(/[\\/]/).pop()}</span>{#if s.locked}<Icon name="lock" size={12} />{/if}<span class="grow"></span><span class="mono">{segSec(s).toFixed(1)}s</span></div>
          {#if m?.clip_id}<Waveform clipId={m.clip_id} inPts={String(s.in_pts)} outPts={String(s.out_pts)} />{/if}
          {#if i > 0}<button class="seam quiet" title="接缝预览（前后各 1 秒）" aria-label="接缝预览" onclick={(e) => { e.stopPropagation(); seam(i); }}>⇆</button>{/if}
        </div>
      {/each}
    </div>
  </section>
{/if}

<style>
  .emptyw { margin: 10px; padding: 30px; gap: 12px; }
  .wb { flex: 1; min-height: 0; display: grid; grid-template-columns: 23fr 54fr 23fr; gap: 10px; padding: 10px 10px 0; }
  .wb.narrow { grid-template-columns: 1fr; overflow: auto; }
  .mats, .center, .props { min-height: 0; padding: 10px; }
  .mat img { width: 64px; height: 36px; object-fit: cover; border-radius: 4px; background: #000; }
  .small { font-size: 12px; }
  .props p { margin: 0; }
  .pend { justify-content: flex-start; text-align: left; }
  .track { margin: 10px; padding: 8px; flex: none; }
  .ruler { position: relative; height: 14px; background: var(--hover); border-radius: 4px; cursor: pointer; margin-bottom: 6px; }
  .playhead { position: absolute; top: -2px; bottom: -88px; width: 2px; background: var(--accent); z-index: 2; pointer-events: none; }
  .segs { gap: 2px; align-items: stretch; height: 78px; }
  .seg { position: relative; min-width: 36px; background: var(--hover); border: 2px solid transparent; border-radius: 6px; padding: 2px 6px; overflow: hidden; cursor: grab; display: flex; flex-direction: column; }
  .seg.sel { border-color: var(--accent); }
  .seg.locked { cursor: default; background: repeating-linear-gradient(45deg, var(--hover), var(--hover) 6px, var(--panel) 6px, var(--panel) 12px); }
  .seg.off { opacity: .5; }
  .segtop { font-size: 12px; gap: 4px; }
  .seam { position: absolute; left: -2px; top: 26px; min-height: 22px; padding: 0 3px; font-size: 12px; }
</style>
