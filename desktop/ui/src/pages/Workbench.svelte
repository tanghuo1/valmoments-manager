<script lang="ts">
  // 时间线工作台：左 23% 素材、中 54% 成片预览、右 23% 属性；底部单视频轨 + 原声波形。拖排、拆分、替换、锁定、撤销/重做、另存。
  import { onMount } from 'svelte';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { api, hint, thumbUrl } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { ProjectView, Segment, MediaRef, ClipSummary } from '../lib/types';
  import { fmtTime, ptsToSec, secToPts, ptsStr, big } from '../lib/pts';
  import Icon from '../components/Icon.svelte';
  import Preview from '../components/Preview.svelte';
  import Waveform from '../components/Waveform.svelte';
  import type { Player } from '../lib/player';

  let { onexport }: { onexport: (req: Record<string, unknown>) => void } = $props();

  let player = $state<Player>();
  let sel = $state<string | null>(null);
  let playIdx = $state(-1);
  let ptime = $state(0);
  let dragId: string | null = null;
  let busy = $state(false);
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
  const selSeg = $derived(proj?.timeline.find((s) => s.id === sel) ?? null);

  async function edit(e: Record<string, unknown>) {
    if (!pv) return;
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
  async function undo() { if (pv?.can_undo) app.project = await api.undo(pv.id, pv.revision).catch((e) => (app.toast(hint(e), 'error'), pv)); }
  async function redo() { if (pv?.can_redo) app.project = await api.redo(pv.id, pv.revision).catch((e) => (app.toast(hint(e), 'error'), pv)); }

  async function save() {
    if (!pv) return;
    app.project = await api.saveProject(pv.id).catch((e) => (app.toast(hint(e), 'error'), pv));
    if (!app.project?.dirty) app.toast('已保存', 'ok');
  }
  async function saveAs() {
    if (!pv) return;
    const name = prompt('另存为（原工程保持不变）', (proj?.name ?? '集锦') + ' 副本');
    if (!name) return;
    app.project = await api.saveProjectAs(pv.id, name).catch((e) => (app.toast(hint(e), 'error'), pv));
  }
  async function openFile() {
    const f = await openDialog({ title: '打开工程', filters: [{ name: 'ValMoments 工程', extensions: ['vmproj'] }] });
    if (typeof f === 'string') app.project = await api.openProject(f).catch((e) => (app.toast(hint(e), 'error'), app.project));
  }

  // ---------------- 预览：按片段顺序连续播放
  async function playFrom(i: number, offset = 0) {
    const s = proj?.timeline[i];
    if (!s) { playIdx = -1; return; }
    const m = media(s)!;
    playIdx = i;
    if (!m.clip_id) return app.toast('素材缺少库内 ID，无法预览', 'error');
    const at = ptsToSec(s.in_pts, m.time_base, m.start_pts) + offset;
    await player?.open(m.clip_id, { play: true, at });
  }
  onMount(() => {
    const off = player?.on(() => {});
    return () => off?.();
  });
  $effect(() => {
    if (!player) return;
    const off = player.on((st) => {
      ptime = st.time;
      const s = proj?.timeline[playIdx];
      if (!s || st.state !== 'playing') return;
      const m = media(s)!;
      const end = ptsToSec(s.out_pts, m.time_base, m.start_pts);
      if (st.time >= end - 0.01) void playFrom(playIdx + 1); // 跨段连续
    });
    return () => off();
  });
  const head = $derived.by(() => {
    const s = proj?.timeline[playIdx];
    if (!s) return 0;
    const m = media(s)!;
    return starts[playIdx] + Math.max(0, ptime - ptsToSec(s.in_pts, m.time_base, m.start_pts));
  });
  function seekTimeline(e: MouseEvent, el: HTMLElement) {
    const r = el.getBoundingClientRect();
    const t = ((e.clientX - r.left) / r.width) * total;
    const i = starts.findIndex((a, k) => t >= a && t < a + segSec(proj!.timeline[k]));
    if (i >= 0) void playFrom(i, t - starts[i]);
  }
  function seam(i: number) { if (i > 0) void playFrom(i - 1, Math.max(0, segSec(proj!.timeline[i - 1]) - 1)); }

  // ---------------- 编辑操作
  function split() {
    const s = selSeg ?? proj?.timeline[playIdx];
    if (!s) return;
    const m = media(s)!;
    const at = secToPts(ptime, m.time_base, m.start_pts);
    if (at <= big(s.in_pts) || at >= big(s.out_pts)) return app.toast('播放头需要在所选片段内部', 'error');
    void edit({ op: 'split', segment_id: s.id, at_pts: Number(at), new_id: `${s.id}-${Date.now().toString(36)}` });
  }
  async function markIO(which: 'in' | 'out') {
    const s = selSeg;
    if (!s) return;
    const fr = await player?.markAt();
    if (!fr) return;
    const ip = which === 'in' ? fr.start_pts : String(s.in_pts);
    const op = which === 'out' ? fr.end_pts : String(s.out_pts);
    if (BigInt(op) <= BigInt(ip)) return app.toast('区间至少一帧', 'error');
    void edit({ op: 'set_range', segment_id: s.id, in_pts: Number(ip), out_pts: Number(op) });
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
    // 先把素材加进工程，再替换（两步合成一次撤销由后端 Batch 完成）
    const r = app.ranges[c.id];
    const tmp = await api.addToProject(pv.id, pv.revision, [{ clip_id: c.id, in_pts: r?.in, out_pts: r?.out }]).catch((e) => (app.toast(hint(e), 'error'), null));
    if (!tmp) return;
    const added = tmp.project.timeline[tmp.project.timeline.length - 1];
    app.project = await api.applyEdit(tmp.id, tmp.revision, {
      op: 'batch',
      edits: [
        { op: 'replace', segment_id: s.id, media_id: added.media_id, in_pts: Number(added.in_pts), out_pts: Number(added.out_pts) },
        { op: 'remove', segment_id: added.id },
      ],
    }).catch((e) => (app.toast(hint(e), 'error'), tmp));
  }
  async function reconnect(mediaId: string) {
    if (!pv) return;
    const f = await openDialog({ title: '重新连接素材', filters: [{ name: '视频', extensions: ['mp4', 'mov', 'mkv'] }] });
    if (typeof f !== 'string') return;
    try {
      app.project = await api.reconnectMedia(pv.id, pv.revision, mediaId, f, false);
    } catch (e: any) {
      if (e?.code === 'RECONNECT_MISMATCH' && (await app.confirm({ title: '素材不一致', body: e.message + '。仍要使用这个文件吗？', ok: '仍然使用' }))) {
        app.project = await api.reconnectMedia(pv.id, pv.revision, mediaId, f, true).catch((x) => (app.toast(hint(x), 'error'), pv));
      } else app.toast(hint(e), 'error');
    }
  }
  export function key(e: KeyboardEvent): boolean {
    if ((e.target as HTMLElement).closest('input,select,textarea')) return false;
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z') { e.preventDefault(); void (e.shiftKey ? redo() : undo()); return true; }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'y') { e.preventDefault(); void redo(); return true; }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') { e.preventDefault(); void save(); return true; }
    if (e.key === 'Delete' && sel) { e.preventDefault(); void edit({ op: 'remove', segment_id: sel }); return true; } // 只移除工程片段
    if (e.key === ' ') { e.preventDefault(); player?.togglePlay(); return true; }
    if (e.key === 'ArrowRight') { e.preventDefault(); void player?.step('next'); return true; }
    if (e.key === 'ArrowLeft') { e.preventDefault(); void player?.step('prev'); return true; }
    if (e.key.toLowerCase() === 'i') { void markIO('in'); return true; }
    if (e.key.toLowerCase() === 'o') { void markIO('out'); return true; }
    return false;
  }
  const canvasAspect = $derived<[number, number]>(proj ? [proj.output.width, proj.output.height] : [16, 9]);
</script>

{#if !pv || !proj}
  <div class="emptyw panel col">
    <h2>还没有打开的工程</h2>
    <p class="dim">在素材库勾选几段片段后点「制作集锦」，或打开已保存的工程。</p>
    <div class="row"><button class="primary" onclick={() => (app.page = 'library')}>去素材库</button><button onclick={openFile}>打开工程…</button></div>
  </div>
{:else}
  <div class="wb" class:narrow={app.narrow === 'narrow'}>
    <section class="mats panel col" aria-label="素材">
      <h3>选片篮</h3>
      <div class="scroll col grow">
        {#each app.basket as id}
          {@const c = app.basketInfo[id]}
          {#if c}<div class="mat row"><img alt="" src={thumbUrl(c, 120)} /><span class="ellipsis grow">{c.agent ?? c.file_name}</span></div>{/if}
        {/each}
      </div>
      <button disabled={!app.basket.length || pv.read_only} onclick={addBasket}><Icon name="plus" />加到时间线末尾</button>
      <button class="quiet" onclick={openFile}>打开工程…</button>
    </section>
    <section class="center panel col" aria-label="成片预览" tabindex="-1">
      <div class="row spread">
        <h2 class="ellipsis">{proj.name ?? '集锦'}{pv.dirty ? ' *' : ''}</h2>
        <div class="row">
          <button class="quiet" aria-label="撤销（Ctrl+Z）" title="撤销（Ctrl+Z）" disabled={!pv.can_undo} onclick={undo}><Icon name="undo" /></button>
          <button class="quiet" aria-label="重做（Ctrl+Y）" title="重做（Ctrl+Y）" disabled={!pv.can_redo} onclick={redo}><Icon name="redo" /></button>
          <button onclick={save}><Icon name="save" />保存</button>
          <button onclick={saveAs}>另存为</button>
          <button class="primary" disabled={!!pv.plan_error || pv.offline.length > 0} title={pv.offline.length ? '有离线素材，先重新连接' : pv.plan_error ?? ''} onclick={() => onexport({ project_id: pv.id })}><Icon name="out" />导出</button>
        </div>
      </div>
      <Preview bind:player aspect={canvasAspect} fit={proj.timeline[playIdx]?.fit ?? 'stretch'} overlay={playIdx < 0 ? '点时间线或「播放」预览成片' : ''} />
      <div class="row">
        <button class="primary" onclick={() => (playIdx < 0 ? playFrom(0) : player?.togglePlay())}><Icon name="play" />播放</button>
        <span class="mono dim">{fmtTime(head, true)} / {fmtTime(total, true)}</span>
        <span class="grow"></span>
        <span class="dim small">{proj.output.width}×{proj.output.height} · {proj.output.fps[0] / proj.output.fps[1]} fps{pv.upscaled ? ' · 含放大' : ''}</span>
      </div>
      {#if pv.plan_error}<div class="err small">{pv.plan_error}</div>{/if}
      {#if pv.offline.length}<div class="warn small">有 {pv.offline.length} 段素材离线，位置和时长已保留，重新连接后才能导出。</div>{/if}
    </section>
    <section class="props panel col" aria-label="属性">
      <h3>片段属性</h3>
      {#if selSeg}
        {@const m = media(selSeg)!}
        <div class="dim small ellipsis" title={m.path}>{m.path.split(/[\\/]/).pop()}</div>
        <div class="mono">{fmtTime(ptsToSec(selSeg.in_pts, m.time_base, m.start_pts), true)} – {fmtTime(ptsToSec(selSeg.out_pts, m.time_base, m.start_pts), true)}（{segSec(selSeg).toFixed(2)} 秒）</div>
        <div class="row wrap">
          <button disabled={selSeg.locked} onclick={() => markIO('in')}>I 设首帧</button>
          <button disabled={selSeg.locked} onclick={() => markIO('out')}>O 设末帧</button>
        </div>
        <label class="col">画幅
          <select disabled={selSeg.locked} value={selSeg.fit} onchange={(e) => edit({ op: 'set_fit', segment_id: selSeg!.id, fit: (e.target as HTMLSelectElement).value })}>
            <option value="stretch">游戏拉伸（填满）</option><option value="contain">等比（补黑边）</option><option value="cover">等比裁切</option>
          </select>
        </label>
        <div class="row wrap">
          <button onclick={() => edit({ op: 'set_locked', segment_id: selSeg!.id, locked: !selSeg!.locked })}><Icon name={selSeg.locked ? 'unlock' : 'lock'} />{selSeg.locked ? '解锁' : '锁定'}</button>
          <button disabled={selSeg.locked} onclick={split}><Icon name="split" />在播放头拆分</button>
          <button disabled={selSeg.locked} onclick={replaceWithPreview}>替换为预览片段</button>
          <button disabled={selSeg.locked} onclick={() => edit({ op: 'remove', segment_id: selSeg!.id })}><Icon name="trash" />移出工程</button>
          {#if pv.offline.includes(m.id)}<button class="primary" onclick={() => reconnect(m.id)}>重新连接…</button>{/if}
        </div>
        <p class="dim small">移出工程只影响这份工程，原片不变。</p>
      {:else}
        <p class="dim">在时间线上选择一个片段。</p>
      {/if}
    </section>
  </div>
  <section class="track panel" aria-label="时间线">
    <div class="ruler" role="presentation" onclick={(e) => seekTimeline(e, e.currentTarget as HTMLElement)}>
      <div class="playhead" style="left:{total ? (head / total) * 100 : 0}%"></div>
    </div>
    <div class="segs row" role="list">
      {#each proj.timeline as s, i (s.id)}
        {@const m = media(s)}
        <div class="seg" class:sel={sel === s.id} class:locked={s.locked} class:off={m && pv.offline.includes(m.id)} role="listitem" tabindex="0"
          style="flex:{segSec(s)} 0 0" draggable={!s.locked}
          ondragstart={() => (dragId = s.id)} ondragover={(e) => e.preventDefault()} ondrop={() => drop(s.id)}
          onclick={() => (sel = s.id)} ondblclick={() => playFrom(i)} onkeydown={(e) => e.key === 'Enter' && playFrom(i)}
          aria-label="第 {i + 1} 段，{segSec(s).toFixed(1)} 秒{s.locked ? '，已锁定' : ''}">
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
