// 前端交互回归的公共部分：真实生产构建 + 真实视频解码 + 模拟 Tauri 后端（记录每条 IPC 请求）。
// 只能证明界面状态与发出的请求是否正确；真实文件读写由 Rust 测试和 Media 组覆盖。
const fs = require('fs');
const path = require('path');

let pw;
try {
  pw = require('playwright-core');
} catch {
  pw = null;
}

const FIX = path.join(__dirname, 'fixtures');

async function launch() {
  if (!pw) return { error: '缺少 playwright-core（pnpm install 后可用）' };
  const args = ['--autoplay-policy=no-user-gesture-required', '--mute-audio', '--disable-dev-shm-usage'];
  const tries = [];
  if (process.env.VM_BROWSER) tries.push({ executablePath: process.env.VM_BROWSER });
  if (process.platform === 'win32') tries.push({ channel: 'msedge' });
  tries.push({}); // PLAYWRIGHT_BROWSERS_PATH 下的 chromium
  let last;
  for (const t of tries) {
    try {
      return { browser: await pw.chromium.launch({ headless: true, args, ...t }) };
    } catch (e) {
      last = e;
    }
  }
  return { error: '找不到可用的浏览器：' + String(last?.message ?? last).split('\n')[0] };
}

/** 在页面里安装模拟后端。cfg 可在测试中用 window.__mock 修改。 */
function mockInit(fmt) {
  return `(() => {
  const FMT = ${JSON.stringify(fmt)};
  const CLIPS = {
    clipA: { id: 'clipA', file_name: '校准 A.mp4', tb: [1, 90000], dur: 2970000, w: 960, h: 720, dar: [4, 3], label: '4:3' },
    clipB: { id: 'clipB', file_name: '校准 B.mp4', tb: [1, 60000], dur: 1620000, w: 960, h: 720, dar: [4, 3], label: '4:3' },
    clipW: { id: 'clipW', file_name: '原生 16比9.mp4', tb: [1, 90000], dur: 2970000, w: 1920, h: 1080, dar: [16, 9], label: '16:9', url: 'clipA' },
    clipBad: { id: 'clipBad', file_name: '损坏.mp4', tb: [1, 90000], dur: 900000, w: 960, h: 720, dar: [4, 3], label: '4:3', fail: true },
  };
  const summary = (c, i) => ({ id: c.id, file_name: c.file_name, path: 'D:/测试/' + c.file_name, size: 1000000, duration_ms: Math.round(c.dur * c.tb[0] / c.tb[1] * 1000),
    status: 'ok', time_ms: 1700000000000 - i * 1000, kills: 3, kills_manual: false, favorite: false, tags: [], agent: '合成 ' + c.id.slice(4), map: '测试图',
    media_version: 1, match_key: null, won: null, type_name: null, score: null, kda: null, anchor_ms: null });
  window.__mock = { delay: {}, saveFail: null, resolveDelay: {}, order: ['clipA', 'clipB', 'clipW', 'clipBad'] };
  window.__trace = [];
  let cbid = 0; const cbs = {}; window.__handlers = {};
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const projects = {};
  const view = (p) => ({ ...p, total_sec: p.project.timeline.reduce((s, x) => { const m = p.project.media.find((mm) => mm.id === x.media_id); return s + (Number(x.out_pts) - Number(x.in_pts)) * m.time_base[0] / m.time_base[1]; }, 0),
    offline: p.offline ?? [], changed: p.changed ?? [], plan: {}, plan_error: null, upscaled: false, autosave_error: p.autosave_error ?? null, recovery: p.recovery ?? null, saved_current: p.saved_current ?? null, save_issue: p.save_issue ?? null,
    can_undo: p.hist ? p.hist.length > 0 : p.revision > 1, can_redo: p.fut ? p.fut.length > 0 : false, read_only: !!p.ro, read_only_reason: p.ro ?? null, conflict: p.conflict ?? null,
    unverified: p.project.media.filter((m) => !m.clip_id && !m.ident && p.project.timeline.some((x) => x.media_id === m.id)).map((m) => m.id) });
  // 模拟后端的撤销栈：每次成功编辑记录一份快照（与 Rust EditSession 一致：一次编辑 = 一条记录）
  const snap = (p) => JSON.parse(JSON.stringify(p.project));
  const commit = (p) => { p.hist = p.hist ?? []; p.fut = []; p.hist.push(snap(p)); };
  let pcount = 0;
  function mediaOf(cid, mid) { const c = CLIPS[cid]; return { id: mid, clip_id: cid, path: 'D:/测试/' + c.file_name, time_base: c.tb, fps: [60, 1], duration_pts: c.dur, start_pts: 0, width: c.w, height: c.h, sar: [1, 1], rotation: 0, media_version: 1 }; }
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
    transformCallback(fn) { cbs[++cbid] = fn; return cbid; },
    unregisterCallback() {},
    convertFileSrc() { return 'http://vm.test/none'; },
    invoke: async (cmd, args) => {
      window.__trace.push({ cmd, args: args ? JSON.parse(JSON.stringify(args)) : null, t: performance.now() });
      const M = window.__mock;
      if (cmd === 'plugin:event|listen') { window.__handlers[args.event] = cbs[args.handler]; return ++cbid; }
      if (cmd === 'bootstrap') return { prefs: M.prefs ?? {}, version: '0.2', sources: [{ id: 's', kind: 'clip_dir' }], index_version: 1, clip_count: 3, unfinished_jobs: [], templates: [], suggested_dirs: [], tools_ok: true };
      if (cmd === 'search_clips') {
        // 第七轮 A：可按查询词注入延迟与结果；回包原样带回 request_id 并附模拟的后端三段耗时（真实数值由 vmtest searchtrace 提供，见 e2e/search-bench.cjs）
        const q = args.query; const d = M.searchDelay?.[q.text]; if (d) await sleep(d);
        if (M.searchResponder) { const r = M.searchResponder(q); if (r) return r; }
        const items = (M.searchOrder?.[q.text] ?? M.order).map((k, i) => summary(CLIPS[k], i));
        return { items, total: items.length, counts: { all: items.length }, hidden_selected: 0, next_offset: null, index_version: 1, seq: q.seq,
          request_id: q.request_id ?? undefined, timing: { request_id: q.request_id ?? null, recv_us: 5, search_us: 50, serialize_us: 20 } };
      }
      if (cmd === 'list_recoverable') return M.pendingList ?? [];
      if (cmd === 'reopen_pending') { const p = Object.values(projects)[0]; p.recovery = { key: args.key, error: null, autosave_path: 'x', autosave_ms: 2, file_ms: 1, segments: 3 }; return view(p); }
      if (cmd === 'list_jobs' || cmd === 'list_projects') return [];
      if (cmd === 'open_clip') {
        const c = CLIPS[args.clipId];
        const d = M.delay[args.clipId]; if (d) { M.delay[args.clipId] = d.slice(1); if (d[0]) await sleep(d[0]); }
        if (!c || c.fail) throw { code: 'UNSUPPORTED_STREAM', message: '无法读取这个视频（测试注入）' };
        return { clip_id: c.id, seq: args.seq, url: 'http://vm.test/' + (c.url ?? c.id) + '.' + FMT + '?s=' + args.seq, media_version: 1,
          probe: { video: { start_pts: 0, duration_pts: c.dur, width: c.w, height: c.h, time_base: c.tb, avg_fps: [60, 1], r_fps: [60, 1], sar: [1, 1], rotation: 0, codec: 'h264', index: 0, pix_fmt: 'yuv420p' }, audio: null },
          dar: c.dar, aspect_label: c.label, display_w: c.w, display_h: c.h, direct_play: true, has_proxy: false, note: null };
      }
      if (cmd === 'resolve_frame') {
        const c = CLIPS[args.clipId]; const f = c.tb[1] / 60; // 每帧的 PTS 数
        const d = M.resolveDelay[args.clipId]; if (d) await sleep(d);
        let i = Math.floor(Number(args.pts) / f); if (args.step === 'next') i++; if (args.step === 'prev') i = Math.max(0, i - 1);
        return { index_in_window: 0, start_pts: String(i * f), end_pts: String((i + 1) * f), start_sec: i / 60, end_sec: (i + 1) / 60 };
      }
      // 第七轮 B：直接渲染命令层测试生成的真实视图（ui/e2e/fixtures/b-matrix.json）
      if (M.rawView && (cmd === 'new_project' || cmd === 'get_project')) return JSON.parse(JSON.stringify(M.rawView));
      if (cmd === 'new_project') {
        const media = [], timeline = [];
        args.req.items.forEach((it, i) => { const m = mediaOf(it.clip_id, 'm' + (i + 1)); media.push(m);
          timeline.push({ id: 's' + (i + 1), media_id: m.id, in_pts: it.in_pts ?? 0, out_pts: it.out_pts ?? m.duration_pts, fit: 'stretch', speed: [1, 1], locked: false, transition: 'cut' }); });
        if (M.projectOverride) { const o = M.projectOverride(media, timeline); media.splice(0, media.length, ...o.media); timeline.splice(0, timeline.length, ...o.timeline); }
        const pid = 'p' + (++pcount);
        const p = { id: pid, revision: 1, dirty: !M.cleanProjects, path: null, hist: [], fut: [], project: { version: 1, id: pid, name: '测试工程 ' + pcount, media, timeline, output: { width: 1280, height: 720, fps: [60, 1] } } };
        // 恢复提示只会出现在刚从磁盘打开的已保存工程上（无修改、无撤销记录）
        if (M.recovery) { p.recovery = M.recovery; p.dirty = false; p.path = 'D:/工程/测试.vmproj'; }
        if (M.nullClipIdx) M.nullClipIdx.forEach((i) => { media[i].clip_id = null; media[i].media_version = null; });
        // 只读：草稿未能归档（后端统一判定，原因原样显示）
        if (M.conflict) { p.conflict = M.conflict; p.dirty = true; }
        if (M.readOnly) { p.ro = M.readOnly; p.dirty = false; p.path = 'D:/工程/测试.vmproj'; p.recovery = { key: '', error: '无法把草稿移到安全位置（测试），工程以只读打开以免覆盖它', autosave_path: 'x', autosave_ms: 2, file_ms: 1, segments: 2 }; }
        if (M.offlineIdx) p.offline = M.offlineIdx.map((i) => media[i].id);
        if (M.changedIdx) p.changed = M.changedIdx.map((i) => media[i].id);
        projects[pid] = p; return view(p);
      }
      if (cmd === 'resolve_recovery') {
        const p = projects[args.id];
        if (args.action === 'restore' && args.expectedRevision != null && args.expectedRevision !== p.revision) throw { code: 'STALE_REVISION', message: '过期' };
        if (args.action === 'retry_archive') { if (M.archiveStillFails) throw { code: 'IO', message: '无法把草稿移到安全位置（仍然失败）' }; p.ro = null; p.recovery = { key: 'k-arch', error: null, autosave_path: 'x', autosave_ms: 2, file_ms: 1, segments: 2 }; return view(p); }
        if (p.ro && args.action === 'restore') throw { code: 'READ_ONLY', message: p.ro };
        // 第七轮 W1：来源不可靠的草稿恢复后成为冲突草稿（只能另存）
        if (args.action === 'restore' && p.recovery?.source_conflict) p.conflict = p.recovery.source_conflict + '。为免覆盖，这份草稿不会保存回原位置';
        p.recovery = null;
        if (args.action === 'restore') { p.saved_current = (p.dirty || p.hist.length) ? 'saved-' + p.id : null; p.hist = []; p.fut = []; p.dirty = true; p.revision++; }
        return view(p);
      }
      if (['apply_edit', 'undo_project', 'redo_project', 'reconnect_media', 'replace_segment', 'add_to_project'].includes(cmd) && projects[args.id]?.ro) throw { code: 'READ_ONLY', message: projects[args.id].ro };
      if (cmd === 'apply_edit') {
        const p = projects[args.id]; if (args.expectedRevision !== p.revision) throw { code: 'STALE_REVISION', message: '过期' };
        const e = args.edit; const s = p.project.timeline.find((x) => x.id === e.segment_id);
        if (['remove', 'replace', 'set_range', 'split'].includes(e.op) && !s) throw { code: 'NOT_FOUND', message: '片段不存在' };
        commit(p);
        if (e.op === 'remove') p.project.timeline = p.project.timeline.filter((x) => x.id !== e.segment_id);
        if (e.op === 'set_locked' && s) s.locked = e.locked;
        if (e.op === 'batch') for (const x of e.edits) {
          const t = p.project.timeline.find((y) => y.id === x.segment_id);
          if (x.op === 'replace' && t) { t.media_id = x.media_id; t.in_pts = x.in_pts; t.out_pts = x.out_pts; }
          if (x.op === 'remove') p.project.timeline = p.project.timeline.filter((y) => y.id !== x.segment_id);
          if (x.op === 'add_media') p.project.media.push(x.media);
        }
        if (e.op === 'set_range' && s) { s.in_pts = e.in_pts; s.out_pts = e.out_pts; }
        if (e.op === 'split' && s) { const b = { ...s, id: e.new_id, in_pts: e.at_pts }; s.out_pts = e.at_pts; p.project.timeline.splice(p.project.timeline.indexOf(s) + 1, 0, b); }
        if (e.op === 'reorder') { p.project.timeline = e.order.map((id) => p.project.timeline.find((x) => x.id === id)); }
        p.revision++; p.dirty = true; if (M.autosaveFail) p.autosave_error = '自动保存失败：磁盘已满（测试注入）'; return view(p);
      }
      if (cmd === 'undo_project' || cmd === 'redo_project') {
        const p = projects[args.id]; if (args.expectedRevision !== p.revision) throw { code: 'STALE_REVISION', message: '过期' };
        const [from, to] = cmd === 'undo_project' ? [p.hist, p.fut] : [p.fut, p.hist];
        if (from?.length) { to.push(snap(p)); p.project = from.pop(); }
        p.revision++; return view(p);
      }
      if (cmd === 'add_to_project') {
        const p = projects[args.id]; if (args.expectedRevision !== p.revision) throw { code: 'STALE_REVISION', message: '过期' };
        commit(p);
        for (const it of args.items) { const m = mediaOf(it.clip_id, 'm' + (p.project.media.length + 1)); p.project.media.push(m);
          p.project.timeline.push({ id: 's' + (p.project.timeline.length + 1) + 'x', media_id: m.id, in_pts: it.in_pts ?? 0, out_pts: it.out_pts ?? m.duration_pts, fit: 'stretch', speed: [1, 1], locked: false, transition: 'cut' }); }
        p.revision++; p.dirty = true; return view(p);
      }
      if (cmd === 'replace_segment') {
        const p = projects[args.id]; if (args.expectedRevision !== p.revision) throw { code: 'STALE_REVISION', message: '过期' };
        const s = p.project.timeline.find((x) => x.id === args.segmentId); if (!s) throw { code: 'NOT_FOUND', message: '片段不存在' };
        if (s.locked) throw { code: 'LOCKED', message: '片段已锁定' };
        commit(p);
        const m = mediaOf(args.item.clip_id, 'm' + (p.project.media.length + 1)); p.project.media.push(m);
        s.media_id = m.id; s.in_pts = args.item.in_pts ?? 0; s.out_pts = args.item.out_pts ?? m.duration_pts;
        p.revision++; p.dirty = true; return view(p);
      }
      if (cmd === 'reconnect_media') {
        const p = projects[args.id]; if (args.expectedRevision !== p.revision) throw { code: 'STALE_REVISION', message: '过期' };
        // V3：后端按脚本依次给出差异与一次性凭据；只有带着最后一次给出的凭据才登记（文件再变 → 新凭据）
        // 第七轮 W5：规格不符也只认后端给出的一次性凭据；force 不能代替
        if (M.mismatchScript) {
          if (M.mismatchScript.length) { const t = M.mismatchScript.shift(); M.lastIssued = t.token; throw { code: 'RECONNECT_MISMATCH', message: t.msg, details: { diffs: ['分辨率不同'], confirm_token: t.token } }; }
          if (args.confirmToken !== M.lastIssued) throw { code: 'RECONNECT_MISMATCH', message: '需要重新确认', details: { diffs: ['分辨率不同'], confirm_token: 'mz' } };
        }
        if (M.staleScript) {
          if (M.staleScript.length) { const t = M.staleScript.shift(); M.lastIssued = t.token; throw { code: 'RECONNECT_STALE', message: t.msg, details: { clip_id: 'old', confirm_token: t.token } }; }
          if (args.confirmToken !== M.lastIssued) throw { code: 'RECONNECT_STALE', message: '需要重新确认', details: { clip_id: 'old', confirm_token: 'tz' } };
        }
        commit(p);
        p.offline = (p.offline ?? []).filter((x) => x !== args.mediaId); p.changed = (p.changed ?? []).filter((x) => x !== args.mediaId);
        const m = p.project.media.find((x) => x.id === args.mediaId); m.path = args.newPath;
        // 后端登记所选文件并返回可播放的 ID；VM 注入 reconnectNullId 模拟异常返回空 ID（安全兜底测试）
        if (M.reconnectNullId) { m.clip_id = null; m.media_version = null; } else if (!m.clip_id) { m.clip_id = M.reconnectClipId ?? 'clipB'; m.media_version = 1; }
        p.revision++; p.dirty = true; return view(p);
      }
      if (cmd === 'plugin:dialog|open') return M.dialogPath ?? null;
      if (cmd === 'get_project') return view(projects[args.id]);
      if (cmd === 'save_project') {
        const p = projects[args.id];
        if (p.ro) throw { code: 'READ_ONLY', message: p.ro };
        if (p.conflict) throw { code: 'SAVE_CONFLICT', message: p.conflict };
        if (M.saveFail) throw M.saveFail;
        // 第七轮 W3：登记失败且文件未还原（只注入一次），之后重试成功
        if (M.saveNotRestored) { M.saveNotRestored = false; p.save_issue = '数据库错误：database is locked；登记失败，文件未还原（还原失败：目标被占用）。原版本备份在「x」，草稿仍保留'; throw { code: 'SAVE_NOT_RESTORED', message: p.save_issue }; }
        p.save_issue = null;
        if (args.expectedRevision != null && args.expectedRevision !== p.revision) throw { code: 'STALE_REVISION', message: '保存期间又有修改' };
        p.dirty = false; p.path = 'D:/工程/测试.vmproj'; return view(p);
      }
      if (cmd === 'close_project') return null;
      if (cmd === 'plan_files') return { op_id: 'op1', action: args.action, total_bytes: 1, dest: null, items: args.clipIds.map((id) => ({ clip_id: id, path: 'D:/测试/' + CLIPS[id].file_name, size: 1, volume_id: 'v', file_id: id, mtime_ms: 1, media_version: 1, content_sig: 'x', target: null, blocked: null })) };
      if (cmd === 'apply_files') return args.plan.items.map((i) => ({ clip_id: i.clip_id, ok: true, message: '完成', new_path: null }));
      if (cmd === 'plan_export') return { plan_id: 'plan-1', plan: { width: args.req.width ?? 1280, height: args.req.height ?? 720, segments: [] }, estimate_bytes: 1, free_bytes: 1e12, encoder: 'libx264', encoder_label: 'CPU', out_dir: 'D:/导出', default_name: 'x' };
      if (cmd === 'encoder_report') return null;
      if (cmd === 'waveform') return null;
      return null;
    },
  };
})();`;
}

async function newPage(browser, fmt, viewport = { width: 1366, height: 800 }) {
  const site = path.resolve(process.env.VM_UI_DIST || path.join(__dirname, '..', 'dist'));
  if (!fs.existsSync(path.join(site, 'index.html'))) throw new Error('VM_UI_DIST 不是已构建的前端目录：' + site);
  const page = await browser.newPage({ viewport });
  page.setDefaultTimeout(6000);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.route('**/*', async (r) => {
    const u = new URL(r.request().url());
    if (u.origin !== 'http://vm.test') return r.abort();
    const m = u.pathname.match(/^\/(clip[A-Z])\.(mp4|webm)$/);
    if (m) {
      const data = fs.readFileSync(path.join(FIX, `${m[1]}.${m[2]}`));
      const range = r.request().headers().range;
      const pos = range ? Number(range.match(/bytes=(\d+)/)?.[1] || 0) : 0;
      return r.fulfill({
        status: range ? 206 : 200,
        contentType: m[2] === 'mp4' ? 'video/mp4' : 'video/webm',
        headers: { 'Accept-Ranges': 'bytes', ...(range ? { 'Content-Range': `bytes ${pos}-${data.length - 1}/${data.length}` } : {}) },
        body: data.subarray(pos),
      });
    }
    const f = path.resolve(site, u.pathname === '/' ? 'index.html' : u.pathname.slice(1));
    if (!f.startsWith(site + path.sep) || !fs.existsSync(f)) return r.abort();
    return r.fulfill({ path: f });
  });
  await page.addInitScript(mockInit(fmt));
  await page.goto('http://vm.test/');
  return { page, errors };
}

async function pickFormat(browser) {
  const p = await browser.newPage();
  const r = await p.evaluate(() => {
    const v = document.createElement('video');
    return { mp4: v.canPlayType('video/mp4; codecs="avc1.42E01E"'), webm: v.canPlayType('video/webm; codecs="vp9"') };
  });
  await p.close();
  return r.mp4 ? 'mp4' : r.webm ? 'webm' : null;
}

module.exports = { launch, newPage, pickFormat };
