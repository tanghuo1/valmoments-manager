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
    offline: [], changed: p.changed ?? [], plan: {}, plan_error: null, upscaled: false, autosave_error: p.autosave_error ?? null, recovery: p.recovery ?? null, can_undo: p.revision > 1, can_redo: false, read_only: false });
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
      if (cmd === 'search_clips') { const items = M.order.map((k, i) => summary(CLIPS[k], i)); return { items, total: items.length, counts: { all: items.length }, hidden_selected: 0, next_offset: null, index_version: 1, seq: args.query.seq }; }
      if (cmd === 'list_jobs' || cmd === 'list_projects' || cmd === 'list_recoverable') return [];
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
      if (cmd === 'new_project') {
        const media = [], timeline = [];
        args.req.items.forEach((it, i) => { const m = mediaOf(it.clip_id, 'm' + (i + 1)); media.push(m);
          timeline.push({ id: 's' + (i + 1), media_id: m.id, in_pts: it.in_pts ?? 0, out_pts: it.out_pts ?? m.duration_pts, fit: 'stretch', speed: [1, 1], locked: false, transition: 'cut' }); });
        if (M.projectOverride) { const o = M.projectOverride(media, timeline); media.splice(0, media.length, ...o.media); timeline.splice(0, timeline.length, ...o.timeline); }
        const p = { id: 'p1', revision: 1, dirty: true, path: null, project: { version: 1, id: 'p1', name: '测试工程', media, timeline, output: { width: 1280, height: 720, fps: [60, 1] } } };
        if (M.recovery) p.recovery = M.recovery;
        projects.p1 = p; return view(p);
      }
      if (cmd === 'resolve_recovery') { const p = projects[args.id]; p.recovery = null; if (args.action === 'restore') { p.dirty = true; p.revision++; } return view(p); }
      if (cmd === 'apply_edit') {
        const p = projects[args.id]; if (args.expectedRevision !== p.revision) throw { code: 'STALE_REVISION', message: '过期' };
        const e = args.edit; const s = p.project.timeline.find((x) => x.id === e.segment_id);
        if (e.op === 'set_range' && s) { s.in_pts = e.in_pts; s.out_pts = e.out_pts; }
        if (e.op === 'split' && s) { const b = { ...s, id: e.new_id, in_pts: e.at_pts }; s.out_pts = e.at_pts; p.project.timeline.splice(p.project.timeline.indexOf(s) + 1, 0, b); }
        if (e.op === 'reorder') { p.project.timeline = e.order.map((id) => p.project.timeline.find((x) => x.id === id)); }
        p.revision++; p.dirty = true; if (M.autosaveFail) p.autosave_error = '自动保存失败：磁盘已满（测试注入）'; return view(p);
      }
      if (cmd === 'undo_project' || cmd === 'redo_project') { const p = projects[args.id]; p.revision++; return view(p); }
      if (cmd === 'get_project') return view(projects[args.id]);
      if (cmd === 'save_project') {
        const p = projects[args.id];
        if (M.saveFail) throw M.saveFail;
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
