<script lang="ts">
  // 模板成片：左 38% 选模板（默认击杀速剪），右侧预览、候选理由、入选顺序与预计时长。缺素材留空提示；重新生成另建草稿。
  import { api, hint, thumbUrl } from '../lib/api';
  import { app, settleProject } from '../lib/state.svelte';
  import type { DraftView, Template } from '../lib/types';
  import { ratToNum, fmtTime } from '../lib/pts';
  import Icon from '../components/Icon.svelte';

  let { onexport, onworkbench }: { onexport: (req: Record<string, unknown>) => void; onworkbench: () => void } = $props();
  const templates: Template[] = $derived(app.boot?.templates ?? []);
  let tid = $state('kills-18');
  let draft = $state<DraftView | null>(null);
  let busy = $state(false);
  const tpl = $derived(templates.find((t) => t.id === tid));

  async function generate(base?: string) {
    if (!app.basket.length) return app.toast('先在素材库勾选候选片段', 'info');
    // 生成的草稿会成为当前工程：当前工程有未保存修改时先让用户决定（锁定片段从 base 读取，不受影响）
    if (!(await settleProject('生成新草稿', { keepOnDiscard: !!base }))) return;
    busy = true;
    try {
      draft = await api.draftTemplate(tid, [...app.basket], base);
      if (draft.project.project.timeline.length) app.project = draft.project;
      if (!draft.complete) app.toast('有槽位缺少合适的素材，已留空，可补选后重新生成', 'info');
    } catch (e) {
      app.toast(hint(e), 'error');
    } finally {
      busy = false;
    }
  }
  const est = $derived(tpl ? tpl.slots.reduce((s, x) => s + x.before_sec + x.after_sec, 0) : 0);
  function slotName(i: number) {
    const k = tpl?.slots[i]?.required_kills;
    return k ? ['', '', '', '三杀', '四杀', '五杀'][k] : '亮点';
  }
  function clipOf(mediaId: string | null) {
    const m = draft?.project.project.media.find((x) => x.id === mediaId);
    return m?.clip_id ? app.basketInfo[m.clip_id] : undefined;
  }
</script>

<div class={['tp', { narrow: app.narrow === 'narrow' }]}>
  <section class="left panel col" aria-label="模板">
    <h3>选择模板</h3>
    {#each templates as t}
      <button class="tcard col" aria-pressed={tid === t.id} onclick={() => (tid = t.id)}>
        <b>{t.name}</b>
        <span class="small">{t.id === 'kills-18' ? '切点紧凑 · 只留交火' : t.id === 'highlight-review' ? '最高亮点开场 · 其余按时间' : '单段长镜头 · 保留完整过程'}</span>
        <span class="small">{t.slots.length} 段 · 约 {t.slots.reduce((s, x) => s + x.before_sec + x.after_sec, 0)} 秒 · 游戏拉伸 16:9</span>
      </button>
    {/each}
    <p class="dim small">候选：选片篮中的 {app.basket.length} 段。事件锚点来自旧版或手工标记，没有锚点的片段不会被猜测截取。</p>
    <button class="primary" disabled={busy || !app.basket.length} onclick={() => generate()}><Icon name="wand" />生成草稿</button>
  </section>
  <section class="right panel col" aria-label="草稿预览">
    <div class="row spread">
      <h2>{tpl?.name ?? '模板'} · 预计 {est} 秒</h2>
      {#if draft}
        <div class="row">
          <button disabled={busy} title="基于当前草稿重新生成，锁定片段保留，结果另存为新草稿" onclick={() => generate(draft?.project.id)}><Icon name="refresh" />重新生成</button>
          <button disabled={!draft.project.project.timeline.length} onclick={onworkbench}>在工作台调整</button>
          <button class="primary" disabled={!draft.project.project.timeline.length || !!draft.project.plan_error} onclick={() => onexport({ project_id: draft!.project.id })}><Icon name="out" />导出</button>
        </div>
      {/if}
    </div>
    {#if !draft}
      <p class="dim">选好模板后点「生成草稿」。草稿是新的工程，不会改动已有的手工版本。</p>
    {:else}
      <ol class="slots col">
        {#each draft.slots as s}
          {const c = $derived(clipOf(s.media_id))}
          <li class={['slot row', { missing: s.status === 'missing' }]}>
            <span class="pill">{slotName(s.slot)}</span>
            {#if c}<img alt="" src={thumbUrl(c, 160)} />{/if}
            <div class="grow col" style="gap:2px">
              <b class="ellipsis">{c ? (c.agent ? `${c.agent} · ${c.map ?? ''}` : c.file_name) : s.status === 'missing' ? '缺少素材' : '已锁定片段'}</b>
              <span class="dim small">{s.reason}{s.range_sec ? ` · ${fmtTime(ratToNum(s.range_sec[0]), true)}–${fmtTime(ratToNum(s.range_sec[1]), true)}` : ''}</span>
            </div>
            <span class="status {s.status}">{({ filled: '已入选', locked: '锁定', missing: '待补选' } as Record<string, string>)[s.status]}</span>
          </li>
        {/each}
      </ol>
      <div class="dim">草稿时长 {draft.project.total_sec.toFixed(1)} 秒 · 输出 {draft.project.project.output.width}×{draft.project.project.output.height}</div>
    {/if}
  </section>
</div>

<style>
  .tp { flex: 1; min-height: 0; display: grid; grid-template-columns: 38fr 62fr; gap: 10px; padding: 10px; }
  .tp.narrow { grid-template-columns: 1fr; overflow: auto; }
  .left, .right { padding: var(--pad); min-height: 0; overflow: auto; }
  .tcard { align-items: flex-start; height: auto; padding: 10px 12px; gap: 2px; text-align: left; }
  .small { font-size: 12px; }
  .slots { margin: 0; padding: 0; list-style: none; }
  .slot { padding: 8px; border: 1px solid var(--line); border-radius: var(--radius); }
  .slot.missing { border-style: dashed; border-color: var(--warn); }
  .slot img { width: 96px; height: 54px; object-fit: cover; border-radius: 6px; background: #000; }
  .status { font-size: 12px; }
  .status.missing { color: var(--warn); } .status.filled { color: var(--ok); }
  p { margin: 0; }
</style>
