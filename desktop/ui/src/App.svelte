<script lang="ts">
  import { onMount } from 'svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { api, hint, onLibrary } from './lib/api';
  import { app, settleProject } from './lib/state.svelte';
  import Icon from './components/Icon.svelte';
  import Confirm from './components/Confirm.svelte';
  import Jobs from './components/Jobs.svelte';
  import Library from './pages/Library.svelte';
  import Export from './pages/Export.svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { runBench } from './lib/bench';
  import { installResumeCheck } from './lib/resumecheck';

  // 时间线、模板、设置按需加载
  const loadWorkbench = () => import('./pages/Workbench.svelte');
  const loadTemplates = () => import('./pages/Templates.svelte');
  const loadSettings = () => import('./pages/Settings.svelte');

  let lib: Library | undefined = $state();
  let wb: any = $state();
  let exportReq = $state<Record<string, unknown> | null>(null);
  let exportFrom: typeof app.page = 'library';
  let searchEl: HTMLInputElement | undefined = $state();
  let bootErr = $state<string | null>(null);

  function measure() {
    const w = document.documentElement.clientWidth;
    app.narrow = w <= 690 ? 'narrow' : w <= 860 ? 'mid' : 'wide';
  }

  onMount(() => {
    measure();
    addEventListener('resize', measure);
    api.bootstrap().then((b) => {
      app.boot = b;
      app.indexVersion = b.index_version;
      if (!b.tools_ok) app.toast(b.tools_error ?? '缺少媒体工具', 'error');
      invoke<any>('bench_config').then((cfg) => {
        if (cfg) setTimeout(() => runBench(() => lib?.benchPlayer(), cfg), 1500);
      });
    }).catch((e) => (bootErr = hint(e)));
    const un = onLibrary((e) => (app.indexVersion = e.index_version));
    const w = getCurrentWindow();
    // 关闭窗口：未保存的工程必须明确选择保存、放弃或取消。取消/Esc 留在原窗口；保存失败不退出。
    let closing = false;
    const unClose = w.onCloseRequested(async (ev) => {
      if (!app.project?.dirty) return;
      ev.preventDefault();
      if (closing) return;
      closing = true;
      try {
        if (await settleProject('退出')) await w.destroy();
      } finally {
        closing = false;
      }
    });
    // 崩溃找回：启动时列出比已保存工程新的自动保存草稿
    api.listRecoverable().then((list) => {
      for (const r of list.slice(0, 3)) {
        app.toast(`发现未保存的工程草稿「${r.name ?? '集锦'}」（${r.segments} 段）`, 'info', {
          label: '打开草稿',
          run: async () => {
            if (!(await settleProject('打开草稿'))) return;
            app.project = await (r.pending && r.key ? api.reopenPending(r.key) : api.openAutosave(r.id)).catch((e) => (app.toast(hint(e), 'error'), app.project));
            app.page = 'workbench';
          },
        });
      }
    }).catch(() => {});
    // 第七轮 D：最小化/还原后的状态自检（只读取、只记录；上报给后端，VM_MEMTRIM_LOG 时写入日志）
    const unResume = installResumeCheck(() => {
      const sec = document.querySelector(app.page === 'workbench' ? 'section[aria-label="成片预览"]' : 'section[aria-label="预览与截取"]');
      const v = sec?.querySelector('video') as HTMLVideoElement | null;
      const segs = [...document.querySelectorAll('.seg')];
      const si = segs.findIndex((x) => x.classList.contains('sel'));
      return {
        page: app.page,
        scroll: (document.querySelector('.list[role=listbox]') as HTMLElement | null)?.scrollTop ?? null,
        highlight: app.highlight,
        previewId: app.previewId,
        player: v && v.currentSrc ? { playing: !v.paused, t: v.currentTime, volume: v.volume, muted: v.muted } : null,
        project: app.project ? { id: app.project.id, revision: app.project.revision, dirty: app.project.dirty, selected: si >= 0 ? '#' + si : null } : null,
        jobs: Object.fromEntries(app.jobs.map((j) => [j.id, j.state])),
      };
    }, (r) => void invoke('report_resume', { record: r }).catch(() => {}));
    return () => { removeEventListener('resize', measure); un.then((f) => f()); unClose.then((f) => f()); unResume(); };
  });

  function goExport(req: Record<string, unknown>) {
    exportFrom = app.page === 'export' ? 'library' : app.page;
    exportReq = req;
    app.page = 'export';
  }
  async function makeProject() {
    if (!app.basket.length) return app.toast('先勾选片段', 'info');
    if (!(await settleProject('新建工程'))) return;
    try {
      const items = app.basket.map((id) => ({ clip_id: id, in_pts: app.ranges[id]?.in, out_pts: app.ranges[id]?.out, fit: (app.aspect === 'stretch' ? 'stretch' : 'contain') as 'stretch' | 'contain' }));
      app.project = await api.newProject({ items, aspect: app.aspect === 'stretch' ? 'wide16x9' : 'original', fps: 60 });
      app.page = 'workbench';
    } catch (e) {
      app.toast(hint(e), 'error');
    }
  }

  function onKey(e: KeyboardEvent) {
    if (app.confirmReq) return;
    if (e.key === 'Escape') {
      // 依次关闭最上层：任务面板 → 全屏 → 导出页 → 窄窗预览/同场视图
      if (app.jobsOpen) { app.jobsOpen = false; return; }
      if (document.fullscreenElement) { void document.exitFullscreen(); return; }
      if (app.page === 'export') { app.page = exportFrom; return; }
      if (app.page === 'library' && lib?.escape()) return;
      return;
    }
    if (e.key === 'F5') { e.preventDefault(); void api.rescan(null); app.toast('开始重新扫描', 'info'); return; }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') { e.preventDefault(); searchEl?.focus(); return; }
    if (app.page === 'workbench' && wb?.key) wb.key(e);
  }
  const running = $derived(app.jobs.filter((j) => ['queued', 'running', 'validating', 'committing'].includes(j.state) && j.kind === 'export').length);
</script>

<svelte:window onkeydown={onKey} />

<div class="shell">
  <header class="top row">
    <div class="brand row"><svg width="25" height="25" viewBox="0 0 28 28" aria-hidden="true"><rect width="28" height="28" rx="7" fill="var(--accent)" /><path d="M4 6h5.7l5.6 11.3-2.7 5.4zM14 12l3.1-6H24L17 19z" fill="white" /></svg><span class="name">ValMoments</span></div>
    <nav class="row" aria-label="主导航">
      <button class="quiet" aria-pressed={app.page === 'library'} onclick={() => (app.page = 'library')}><Icon name="grid" /><span class="lbl">素材库</span></button>
      <button class="quiet" aria-pressed={app.page === 'workbench'} onclick={() => (app.page = 'workbench')}><Icon name="film" /><span class="lbl">工程</span></button>
      <button class="quiet" aria-pressed={app.page === 'templates'} onclick={() => (app.page = 'templates')}><Icon name="wand" /><span class="lbl">模板</span></button>
    </nav>
    <div class="search row grow">
      <Icon name="search" />
      <input bind:this={searchEl} bind:value={app.search} oninput={() => (app.searchAt = performance.now())} placeholder="搜索英雄、地图、类型、标签、文件名（空格分词）" aria-label="搜索素材"
        onfocus={() => (app.page = 'library')} onkeydown={(e) => e.key === 'Escape' && ((app.search = ''), (e.target as HTMLInputElement).blur())} />
    </div>
    <button class="quiet" aria-label="任务" title="任务" onclick={() => (app.jobsOpen = !app.jobsOpen)}><Icon name="tasks" /><span class="lbl">任务</span>{#if running}<span class="badge">{running}</span>{/if}</button>
    <button class="quiet" aria-label="设置" title="设置" aria-pressed={app.page === 'settings'} onclick={() => (app.page = 'settings')}><Icon name="gear" /></button>
  </header>

  {#if bootErr}<div class="err pad">启动失败：{bootErr}</div>{/if}

  <main class="col">
    {#if app.boot}
      <div class={['page', { hidden: app.page !== 'library' }]}>
        <Library bind:this={lib} onexport={goExport} onworkbench={makeProject} ontemplates={() => (app.page = 'templates')} />
      </div>
      {#if app.page === 'workbench'}
        {#await loadWorkbench() then m}<div class="page"><m.default bind:this={wb} onexport={goExport} /></div>{/await}
      {:else if app.page === 'templates'}
        {#await loadTemplates() then m}<div class="page"><m.default onexport={goExport} onworkbench={() => (app.page = 'workbench')} /></div>{/await}
      {:else if app.page === 'settings'}
        {#await loadSettings() then m}<div class="page"><m.default /></div>{/await}
      {:else if app.page === 'export'}
        <div class="page"><Export req={exportReq} onback={() => (app.page = exportFrom)} /></div>
      {/if}
    {:else if !bootErr}
      <div class="pad dim">正在打开素材库…</div>
    {/if}
  </main>
</div>

<Jobs />
<Confirm />
<div class="toasts" aria-live="polite">
  {#each app.toasts as t (t.id)}
    <div class="toast panel {t.kind}">{t.text}{#if t.action}<button class="quiet" onclick={t.action.run}>{t.action.label}</button>{/if}</div>
  {/each}
</div>

<style>
  .shell { height: 100%; display: flex; flex-direction: column; }
  .top { height: 52px; flex: none; padding: 0 10px; gap: 8px; background: var(--panel); border-bottom: 1px solid var(--line); }
  .brand { font-weight: 700; gap: 8px; margin-right: 8px; }
  nav { gap: 2px; }
  .search { max-width: 520px; margin: 0 auto; background: var(--bg); border-radius: var(--radius); padding-left: 10px; border: 1px solid var(--line); }
  .search input { border: none; background: transparent; flex: 1; min-width: 60px; }
  .search input:focus { box-shadow: none; }
  .badge { background: var(--accent); color: #fff; border-radius: 99px; font-size: 11px; padding: 0 6px; }
  main { flex: 1; min-height: 0; }
  .page { flex: 1; min-height: 0; display: flex; flex-direction: column; height: 100%; }
  .hidden { display: none; }
  .pad { padding: 20px; }
  .toasts { position: fixed; left: 50%; bottom: 76px; transform: translateX(-50%); display: flex; flex-direction: column; gap: 6px; z-index: 60; }
  .toast { padding: 8px 14px; display: flex; align-items: center; gap: 10px; box-shadow: 0 6px 24px #0004; }
  .toast.error { border-color: var(--accent); }
  .toast.ok { border-color: var(--ok); }
  @media (max-width: 860px) { .lbl, .name { display: none; } }
</style>
