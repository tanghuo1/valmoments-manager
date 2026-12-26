<script lang="ts">
  // 设置：录像目录、旧版迁移（预检 → 确认）、对局来源状态、编码器能力、账号别名、存储与缓存、关于。
  import { onMount } from 'svelte';
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { api, hint } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { EncoderReport, ImportPreview, Source } from '../lib/types';
  import { fmtBytes, fmtDate } from '../lib/pts';
  import Icon from '../components/Icon.svelte';

  let sources = $state<Source[]>([]);
  let preview = $state<ImportPreview | null>(null);
  let previewKind = $state<'config' | 'manifest'>('config');
  let manifestPath = $state<string | undefined>(undefined);
  let report = $state<EncoderReport | null>(null);
  let stats = $state<any>(null);
  let info = $state<any>(null);
  let dups = $state<any[] | null>(null);

  async function refresh() {
    sources = await api.listSources().catch(() => []);
    stats = await api.storageStats().catch(() => null);
    report = await api.encoderReport(false).catch(() => null);
    info = await api.appInfo().catch(() => null);
  }
  onMount(() => { void refresh(); });

  async function addDir(kind: string) {
    const d = await openDialog({ directory: true, title: kind === 'replay_dir' ? '选择对局回放目录' : '选择录像目录' });
    if (typeof d === 'string') { await api.addSource(d, kind).catch((e) => app.toast(hint(e), 'error')); await refresh(); }
  }
  async function remove(s: Source) {
    const ok = await app.confirm({ title: '移除目录', body: '只是不再扫描这个目录，素材记录、收藏和原片都保留。', items: [s.root], ok: '移除' });
    if (ok) { await api.removeSource(s.id).catch((e) => app.toast(hint(e), 'error')); await refresh(); }
  }
  async function previewConfig() {
    previewKind = 'config';
    manifestPath = undefined;
    preview = await api.previewImport('config').catch((e) => (app.toast(hint(e), 'error'), null));
  }
  async function previewManifest() {
    const f = await openDialog({ title: '选择旧版导出清单', filters: [{ name: 'JSON', extensions: ['json'] }] });
    if (typeof f !== 'string') return;
    previewKind = 'manifest';
    manifestPath = f;
    preview = await api.previewImport('manifest', f).catch((e) => (app.toast(hint(e), 'error'), null));
  }
  async function commit() {
    if (!preview) return;
    try {
      const r = await api.commitImport(previewKind, preview, manifestPath);
      app.toast(`导入完成：新增 ${r.new}，复用 ${r.reuse}，待确认 ${r.conflict + r.missing}`, 'ok');
      preview = null;
      await refresh();
      app.boot = await api.bootstrap();
    } catch (e: any) {
      app.toast(hint(e), 'error');
      if (e?.code === 'STALE_REVISION') preview = await api.previewImport(previewKind, manifestPath).catch(() => null);
    }
  }
  async function probeEnc() {
    app.toast('正在逐项试编码…', 'info');
    report = await api.encoderReport(true).catch((e) => (app.toast(hint(e), 'error'), report));
  }
  async function findDups() {
    dups = await api.duplicates().catch((e) => (app.toast(hint(e), 'error'), []));
  }
  const accounts = $derived(sources.filter((s) => s.kind === 'match_source'));
</script>

<div class="st scroll">
  <section class="panel col">
    <div class="row spread"><h2>录像目录</h2><div class="row"><button onclick={() => api.rescan(null).then(() => app.toast('开始重新扫描', 'info'))}><Icon name="refresh" />重新扫描（F5）</button><button class="primary" onclick={() => addDir('clip_dir')}><Icon name="plus" />添加目录</button></div></div>
    {#each sources.filter((s) => s.kind === 'clip_dir' || s.kind === 'replay_dir') as s}
      <div class="src row">
        <span class="pill">{s.kind === 'replay_dir' ? '回放' : '录像'}</span>
        <span class="grow ellipsis" title={s.root}>{s.root}</span>
        <span class="dim small">{s.clips ?? 0} 条 · {s.online ? (s.last_ok_ms ? `扫描于 ${fmtDate(s.last_ok_ms)}` : '等待扫描') : '离线'}</span>
        {#if s.last_error}<span class="warn small">{s.last_error}</span>{/if}
        <button class="quiet" onclick={() => remove(s)}>移除</button>
      </div>
    {:else}
      <p class="dim">还没有目录。</p>
    {/each}
    <button class="quiet" onclick={() => addDir('replay_dir')}>添加对局回放目录（.vrf）</button>
  </section>

  <section class="panel col">
    <h2>对局信息来源</h2>
    <p class="dim small">新录像通过本机「无畏时刻」记录自动关联英雄、地图、胜负和对局。只读取，不改写；读不到时素材照常可用，显示「对局信息待补充」。</p>
    {#each accounts as a}
      <div class="row small"><span class="pill">{a.root === 'aclos' ? '无畏时刻（本机）' : a.root}</span>
        <span>{a.last_ok_ms ? `最后同步 ${fmtDate(a.last_ok_ms)}` : '尚未同步'}</span>
        {#if a.last_error}<span class="warn">失败原因：{a.last_error}</span>{/if}</div>
    {:else}
      <p class="dim small">还没有同步记录（启动扫描后自动检测）。</p>
    {/each}
  </section>

  <section class="panel col">
    <h2>从旧版 ValMoments 迁移</h2>
    <p class="dim small">读取旧版的目录、收藏、手动几杀和偏好。旧版配置只读，不会被修改；新版数据单独存放，可随时回到旧版。</p>
    <div class="row wrap">
      <button onclick={previewConfig} disabled={!app.boot?.legacy_config}>预检旧版配置{app.boot?.legacy_config ? '' : '（未找到）'}</button>
      <button onclick={previewManifest}>导入旧版导出清单…</button>
    </div>
    {#if preview}
      <div class="pv col">
        <div>新增 <b>{preview.new}</b> · 复用 <b>{preview.reuse}</b> · 冲突 <b class="warn">{preview.conflict}</b> · 缺文件 <b class="warn">{preview.missing}</b></div>
        {#each preview.problems as p}<div class="warn small">{p}</div>{/each}
        {#if preview.dirs.length}<div class="small dim">将添加目录：{preview.dirs.join('；')}</div>{/if}
        <ul class="items scroll small">
          {#each preview.items.filter((i) => i.action !== 'reuse' && i.action !== 'new') as it}
            <li><span class="pill">{it.action === 'missing' ? '缺文件' : '冲突'}</span> {it.path}{it.reason ? ` — ${it.reason}` : ''}</li>
          {/each}
        </ul>
        <div class="row"><button onclick={() => (preview = null)}>取消</button><button class="primary" onclick={commit}>确认导入</button></div>
      </div>
    {/if}
  </section>

  <section class="panel col">
    <div class="row spread"><h2>导出编码器</h2><button onclick={probeEnc}><Icon name="refresh" />重新检测</button></div>
    {#if report}
      <div class="small dim">{report.tool_version}</div>
      {#each report.results as r}
        <div class="row small"><span class="pill">{r.encoder}</span>
          {#if r.available && r.decoded_ok}<span class="ok">可用</span>{:else}<span class="dim">不可用</span>{/if}
          <span class="dim">{r.millis} ms</span><span class="dim ellipsis grow" title={r.error}>{r.error}</span></div>
      {/each}
    {:else}
      <p class="dim small">首次启动后台会逐项试编码（NVENC、AMF、QSV、MF、CPU），结果缓存。</p>
    {/if}
  </section>

  <section class="panel col">
    <div class="row spread"><h2>存储</h2><div class="row"><button onclick={findDups}>查找重复文件</button><button onclick={() => api.clearCache().then(refresh)}>清理封面缓存</button></div></div>
    {#if stats}<div class="small">素材 {stats.clips} 条（离线 {stats.offline}）· 原片 {fmtBytes(stats.clip_bytes)} · 封面缓存 {fmtBytes(stats.thumb_cache_bytes)}</div>{/if}
    {#if dups}
      {#if dups.length === 0}<p class="dim small">没有发现重复文件。</p>{/if}
      {#each dups as g}<div class="small">重复 {g.clip_ids.length} 份 · 可省 {fmtBytes(g.reclaimable)}{g.excluded.length ? ` · ${g.excluded.length} 份为收藏/五杀/工程引用，默认保留` : ''}</div>{/each}
      <p class="dim small">只提示，不自动删除。</p>
    {/if}
  </section>

  <section class="panel col">
    <h2>关于</h2>
    {#if info}<div class="small dim">ValMoments Studio {info.version} · 数据目录 {info.data_dir} · {info.ffmpeg ?? '缺少媒体工具'}</div>{/if}
    <p class="small dim">手机传输、维护助手不在本版本范围内。旧版 ValMoments 可继续使用。</p>
  </section>
</div>

<style>
  .st { flex: 1; padding: 10px; display: flex; flex-direction: column; gap: 10px; }
  section { padding: var(--pad); }
  .src { padding: 6px 0; border-bottom: 1px solid var(--line); }
  .small { font-size: 12px; }
  p { margin: 0; }
  .pv { background: var(--bg); padding: 10px; border-radius: var(--radius); }
  .items { max-height: 200px; margin: 0; padding-left: 18px; }
</style>
