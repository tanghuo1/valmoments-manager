<script lang="ts">
  // 任务面板：进度、取消、失败原因、重试；成功后可回看、打开目录。订阅中断后重新拉取。
  import { onMount } from 'svelte';
  import { api, hint, onJob } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { JobSnapshot } from '../lib/types';
  import Icon from './Icon.svelte';

  const seqs = new Map<string, number>();
  async function pull() {
    app.jobs = await api.listJobs().catch(() => app.jobs);
  }
  onMount(() => {
    void pull();
    const un = onJob((e) => {
      const last = seqs.get(e.entity_id) ?? 0;
      if (e.seq <= last) return; // 按实体只接受递增序号
      seqs.set(e.entity_id, e.seq);
      const j = app.jobs.find((x) => x.id === e.entity_id);
      if (!j) { void pull(); return; }
      app.jobs = app.jobs.map((x) => (x.id === e.entity_id ? { ...x, state: e.stage, progress: e.progress, error: e.error, result: e.result ?? x.result } : x));
      if (e.stage === 'succeeded' && j.kind === 'export') app.toast('导出完成', 'ok', { label: '打开位置', run: () => api.revealPath(e.result?.output) });
      if (e.stage === 'failed' && j.kind === 'export') app.toast(`导出失败：${e.error?.message ?? ''}`, 'error');
    });
    const t = setInterval(pull, 5000);
    return () => { un.then((f) => f()); clearInterval(t); };
  });
  const LABEL: Record<string, string> = { queued: '排队中', running: '导出中', validating: '校验中', committing: '保存中', succeeded: '完成', cancelling: '取消中', cancelled: '已取消', failed: '失败', interrupted: '已中断' };
  const exports = $derived(app.jobs.filter((j) => j.kind === 'export'));
  const bg = $derived(app.jobs.filter((j) => j.kind !== 'export' && !['succeeded', 'cancelled', 'failed'].includes(j.state)));
  function title(j: JobSnapshot) {
    return j.request?.name ?? '导出';
  }
</script>

{#if app.jobsOpen}
  <aside class="jobs panel col" aria-label="任务">
    <div class="row spread"><h2>任务</h2><button class="quiet" aria-label="关闭任务面板" onclick={() => (app.jobsOpen = false)}><Icon name="x" /></button></div>
    {#if bg.length}<div class="dim small">后台：{bg.map((j) => (j.kind === 'scan' ? '扫描素材' : '读取视频信息')).join('、')}</div>{/if}
    <div class="scroll col">
      {#each exports as j (j.id)}
        <div class="job col">
          <div class="row spread"><b class="ellipsis">{title(j)}</b><span class="small {j.state === 'failed' ? 'err' : j.state === 'succeeded' ? 'ok' : 'dim'}">{LABEL[j.state]}</span></div>
          {#if ['queued', 'running', 'validating', 'committing', 'cancelling'].includes(j.state)}
            <progress max="1" value={j.progress}></progress>
          {/if}
          {#if j.error && j.state !== 'cancelled'}<div class="err small">{j.error.message}</div>{/if}
          <div class="row">
            {#if ['queued', 'running', 'validating'].includes(j.state)}<button onclick={() => api.cancelJob(j.id).catch((e) => app.toast(hint(e), 'error'))}>取消</button>{/if}
            {#if ['failed', 'cancelled', 'interrupted'].includes(j.state)}
              {#if (j.request?.schema ?? 0) >= 2 && Array.isArray(j.request?.guards)}<button onclick={() => api.retryJob(j.id).then(pull).catch((e) => app.toast(hint(e), 'error'))}><Icon name="refresh" />重试</button>
              {:else}<span class="dim small">旧版本创建的任务无法证明素材来源，不能直接重试；请在工作台重新导出</span>{/if}
            {/if}
            {#if j.state === 'succeeded' && j.result?.output}<button onclick={() => api.revealPath(j.result.output)}><Icon name="folder" />打开位置</button>{/if}
          </div>
        </div>
      {:else}
        <p class="dim">还没有导出任务。</p>
      {/each}
    </div>
  </aside>
{/if}

<style>
  .jobs { position: fixed; right: 10px; top: 62px; bottom: 10px; width: min(360px, 92vw); padding: var(--pad); z-index: 40; box-shadow: 0 10px 40px #0005; }
  .job { padding: 10px 0; border-bottom: 1px solid var(--line); gap: 6px; }
  progress { width: 100%; accent-color: var(--accent); }
  .small { font-size: 12px; }
  p { margin: 0; }
</style>
