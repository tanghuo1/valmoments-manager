<script lang="ts">
  // 导出：左 60% 最终画面（按渲染计划的画幅摆放），右侧配置。提交后冻结参数，防重复点击。
  import { untrack } from 'svelte';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { api, hint, thumbUrl, uid } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { PlanView, EncoderReport } from '../lib/types';
  import { fmtBytes, fmtTime, ratToNum } from '../lib/pts';
  import Icon from '../components/Icon.svelte';

  let { req, onback }: { req: Record<string, unknown> | null; onback: () => void } = $props();
  let plan = $state<PlanView | null>(null);
  let err = $state<string | null>(null);
  let outDir = $state('');
  let name = $state('');
  let encoder = $state<string | null>(null);
  let report = $state<EncoderReport | null>(null);
  let submitted = $state<string | null>(null);
  let submitting = $state(false);
  let requestId = uid();
  let height = $state<number>(0);
  let fps = $state(60);

  async function load() {
    if (!req) return;
    err = null;
    try {
      const r: Record<string, unknown> = { ...req };
      // 单片：只改高度；宽度由 Rust 按画幅（原始比例计 SAR/旋转，或 16:9 拉伸）统一计算，不在前端按 16:9 重算
      if (height && !r.project_id) { r.height = height; delete r.width; }
      if (!r.project_id) r.fps = fps;
      plan = await api.planExport(r);
      outDir ||= plan.out_dir;
      name ||= plan.default_name;
      encoder ??= plan.encoder;
      height ||= plan.plan.height;
      requestId = uid(); // 计划变化 → 新请求
    } catch (e) {
      err = hint(e);
    }
  }
  $effect(() => { req; untrack(() => void load()); });
  $effect(() => { void api.encoderReport(false).then((r) => (report = r)); });

  async function pickDir() {
    const d = await openDialog({ directory: true, title: '选择输出目录', defaultPath: outDir });
    if (typeof d === 'string') outDir = d;
  }
  async function submit() {
    if (!plan || submitting || submitted) return;
    submitting = true;
    try {
      submitted = await api.queueExport({ plan_id: plan.plan_id, request_id: requestId, out_dir: outDir, name, encoder: encoder ?? undefined });
      app.jobsOpen = true;
      app.toast('已加入导出队列', 'ok');
    } catch (e) {
      app.toast(hint(e), 'error');
    } finally {
      submitting = false;
    }
  }
  const p = $derived(plan?.plan);
  const lowSpace = $derived(!!plan && plan.free_bytes != null && plan.free_bytes < plan.estimate_bytes);
  const firstClip = $derived.by(() => {
    if (!req) return null;
    const cid = (req.clip_id as string) ?? app.project?.project.media.find((m) => m.id === app.project?.project.timeline[0]?.media_id)?.clip_id;
    return cid ? { id: cid, media_version: 1 } : null;
  });
  const lay = $derived(p?.segments[0]?.layout);
</script>

<div class={['ex', { narrow: app.narrow !== 'wide' }]}>
  <section class="left panel col" aria-label="最终画面">
    <div class="row"><button class="quiet" onclick={onback}><Icon name="back" />返回编辑</button><h2>导出预览</h2></div>
    {#if p && lay}
      <div class="frame" style="aspect-ratio:{p.width}/{p.height}">
        {#if firstClip}
          <img alt="首段画面" src={thumbUrl(firstClip, 640, Math.round(ratToNum(p.segments[0].in_sec) * 1000))}
            style="left:{(lay.pad_x / p.width) * 100}%;top:{(lay.pad_y / p.height) * 100}%;width:{(Math.min(lay.scale_w, p.width) / p.width) * 100}%;height:{(Math.min(lay.scale_h, p.height) / p.height) * 100}%;object-fit:{lay.fit === 'cover' ? 'cover' : 'fill'}" />
        {/if}
      </div>
      <div class="dim small">首段按「{({ stretch: '游戏拉伸', contain: '等比', cover: '等比裁切' } as Record<string, string>)[lay.fit]}」放入 {p.width}×{p.height}，与成片使用同一份渲染计划。</div>
    {:else if err}
      <div class="err">{err}</div>
    {:else}
      <div class="dim">正在核对…</div>
    {/if}
  </section>
  <section class="right panel col" aria-label="导出设置">
    {#if p}
      <dl class="facts">
        <dt>尺寸</dt><dd>{p.width} × {p.height}（方形像素）</dd>
        <dt>帧率</dt><dd>{ratToNum(p.fps)} fps · 共 {p.total_frames} 帧</dd>
        <dt>时长</dt><dd>{fmtTime(ratToNum(p.total_duration), true)} · {p.segments.length} 段</dd>
        <dt>音频</dt><dd>AAC {p.sample_rate / 1000} kHz 双声道{p.segments.some((s) => s.audio_stream == null) ? ' · 无音轨片段补静音' : ''}</dd>
        <dt>格式</dt><dd>MP4 · H.264 · yuv420p</dd>
        <dt>预计大小</dt><dd>约 {fmtBytes(plan!.estimate_bytes)}{plan!.free_bytes != null ? ` · 剩余 ${fmtBytes(plan!.free_bytes)}` : ''}</dd>
      </dl>
      {#each p.warnings as w}<div class="warn small">{w}</div>{/each}
      {#if !req?.project_id}
        <label class="col small">输出高度（{req?.aspect === 'original' ? '原始比例' : '16:9 拉伸'}，宽度随画幅自动计算）
          <select bind:value={height} onchange={load} disabled={!!submitted}>
            {#each [...new Set([480, 720, 1080, 1440, p.height])].sort((x, y) => x - y) as h}<option value={h}>{h}p</option>{/each}
          </select>
        </label>
        <label class="col small">帧率
          <select bind:value={fps} onchange={load} disabled={!!submitted}><option value={60}>60 fps</option><option value={30}>30 fps</option></select>
        </label>
      {/if}
      <label class="col small">编码器
        <select bind:value={encoder} disabled={!!submitted}>
          {#each report?.results ?? [] as r}
            <option value={r.encoder === 'x264' ? 'libx264' : `h264_${r.encoder}`} disabled={!(r.available && r.decoded_ok)}>
              {({ nvenc: 'NVIDIA 显卡（NVENC）', amf: 'AMD 显卡（AMF）', qsv: 'Intel 核显（QSV）', mf: 'Windows 媒体基础', x264: 'CPU 软件编码（较慢）' } as Record<string, string>)[r.encoder] ?? r.encoder}{r.available && r.decoded_ok ? '' : '（不可用）'}
            </option>
          {/each}
          {#if !report}<option value={encoder}>{plan?.encoder_label ?? '检测中…'}</option>{/if}
        </select>
      </label>
      <label class="col small">输出目录
        <div class="row"><input class="grow" readonly value={outDir} /><button disabled={!!submitted} onclick={pickDir}><Icon name="folder" /></button></div>
      </label>
      <label class="col small">文件名
        <input bind:value={name} disabled={!!submitted} /><span class="dim">已有同名文件时自动编号，不覆盖。</span>
      </label>
      {#if lowSpace}<div class="err small">目标盘空间可能不足。</div>{/if}
      <button class="primary big" disabled={!!submitted || submitting || !encoder || !outDir || !name.trim()} onclick={submit}>
        <Icon name="out" />{submitted ? '已提交' : submitting ? '提交中…' : '开始导出'}
      </button>
      {#if submitted}<button onclick={() => (app.jobsOpen = true)}>查看任务进度</button>{/if}
    {/if}
  </section>
</div>

<style>
  .ex { flex: 1; min-height: 0; display: grid; grid-template-columns: 60fr 40fr; gap: 10px; padding: 10px; }
  .ex.narrow { grid-template-columns: 1fr; overflow: auto; }
  .left, .right { padding: var(--pad); min-height: 0; overflow: auto; }
  .frame { position: relative; background: #000; width: 100%; max-height: 70vh; border-radius: 6px; overflow: hidden; }
  .frame img { position: absolute; }
  .facts { display: grid; grid-template-columns: auto 1fr; gap: 4px 12px; margin: 0; }
  dt { color: var(--dim); } dd { margin: 0; }
  .small { font-size: 12px; }
  .big { min-height: 40px; justify-content: center; }
</style>
