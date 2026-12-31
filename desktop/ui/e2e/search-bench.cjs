// 第七轮 A：查找全链路基准（合成 1k、10k 库各 50 次，协议 vm-bench-protocol/2 的查询序列）。
// 用法：VM_UI_DIST=<dist> node e2e/search-bench.cjs <vmtest searchtrace 输出目录> <结果目录>
// - 后端：vmtest searchtrace 用应用命令同一个 search_json 在同一份合成规则上逐次执行，记录接收/检索/序列化三段（后端进程内时长）并保存完整回包。
// - 前端：真实生产构建 + 真实输入（选择排序、在搜索框输入），记录提交、发请求、收结果、列表更新、首屏可见 5 个时点（页面内 performance.now）。
// - 合并：前端请求号 ↔ 回包里原样带回的请求号；后端三段取 vmtest 同一查询那次的记录（backend_ref），只合并时长，不相减不同进程的时刻。
// - 不含：真实 Tauri IPC（模拟后端在页面内按 vmtest 实测后端时长延迟返回，ipc_ms 只是模拟传输与定时器误差）。每项先改排序再输入词，改排序那次查询单列为 transition，不计入 50 次。
// 退出码：0 两组各 50 次全部 applied 且 5 个时点齐全；1 有缺失；2 浏览器或输入缺失（BLOCKED）。
const fs = require('fs');
const path = require('path');
const { launch, newPage, pickFormat } = require('./harness.cjs');

const traceDir = path.resolve(process.argv[2] || 'search-trace');
const out = path.resolve(process.argv[3] || 'search-bench-out');
fs.mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const pct = (v, p) => { const s = v.filter(Number.isFinite).sort((a, b) => a - b); return s.length ? s[Math.max(0, Math.ceil(p * s.length) - 1)] : null; };

(async () => {
  const backendFile = path.join(traceDir, 'search-trace-backend.json');
  if (!fs.existsSync(backendFile)) { console.log('BLOCKED: 缺少 ' + backendFile); process.exit(2); }
  const backend = JSON.parse(fs.readFileSync(backendFile, 'utf8'));
  const L = await launch();
  if (L.error) { console.log('BLOCKED:', L.error); process.exit(2); }
  const fmt = await pickFormat(L.browser);
  const result = { protocol: backend.protocol, tool: 'e2e/search-bench.cjs', backend_build: backend.build, viewport: '1366x800', sizes: {} };
  let bad = 0;
  try {
    for (const key of ['1k', '10k']) {
      // 完整回包体积大（约 1–1.4 MB/份），证据目录里只存 gzip 版；两种都认（vmtest searchtrace 可原样重生成）
      const rf = path.join(traceDir, `search-trace-responses-${key}.json`);
      const resp = JSON.parse(fs.existsSync(rf) ? fs.readFileSync(rf, 'utf8') : require('zlib').gunzipSync(fs.readFileSync(rf + '.gz')).toString('utf8'));
      const runs = backend[key].runs;
      const { page, errors } = await newPage(L.browser, fmt);
      // 回放：按「词|排序」找到 vmtest 那次的回包；请求号与序号换成本次前端发出的，保留后端三段（backend_ref 指向原记录）
      await page.evaluate((data) => {
        const map = {}; data.runs.forEach((r, i) => { const k = r.text + '|' + r.sort; (map[k] ??= []).push(i); });
        window.__benchUse = [];
        window.__mock.searchResponder = (q) => {
          const k = q.text + '|' + (q.sort ?? 'new');
          const list = map[k];
          if (!list) return null;
          const i = list[window.__benchUse.filter((u) => u.k === k).length % list.length];
          window.__benchUse.push({ k, i, rid: q.request_id });
          const r = JSON.parse(JSON.stringify(data.resp[i]));
          r.seq = q.seq; r.request_id = q.request_id; r.backend_ref = data.runs[i].request_id; r.timing.request_id = q.request_id;
          // 按 vmtest 实测的后端合计时长延迟返回，让往返与输入→首屏包含真实检索耗时（IPC 本身仍是模拟）
          return new Promise((res) => setTimeout(() => res(r), data.runs[i].backend_us / 1000));
        };
      }, { runs, resp });
      const box = page.locator('input[aria-label="搜索素材"]');
      const sortSel = page.locator('select[aria-label="排序"]');
      const settle = async (pred) => page.waitForFunction(pred, null, { timeout: 8000 }).catch(() => null);
      const measured = [];
      for (let i = 0; i < runs.length; i++) {
        const { text, sort } = runs[i];
        const n0 = await page.evaluate(() => window.__vmSearchTrace.marks.length);
        if ((await sortSel.inputValue()) !== sort) {
          await sortSel.selectOption(sort);
          await settle(`(() => { const m = window.__vmSearchTrace.marks; return m.length > ${n0} && m[m.length - 1].outcome !== 'pending' && (m[m.length - 1].visible != null || m[m.length - 1].outcome !== 'applied'); })()`);
        }
        const n1 = await page.evaluate(() => window.__vmSearchTrace.marks.length);
        await box.fill(text);
        await settle(`(() => { const m = window.__vmSearchTrace.marks; return m.length > ${n1} && m[m.length - 1].visible != null; })()`);
        const rid = await page.evaluate((n) => window.__vmSearchTrace.marks[window.__vmSearchTrace.marks.length - 1].request_id, n1);
        measured.push({ i, rid });
        await sleep(30);
      }
      const data = await page.evaluate((ids) => {
        const tr = window.__vmSearchTrace;
        const merged = tr.merged();
        const byId = Object.fromEntries(merged.map((m) => [m.request_id, m]));
        const marks = Object.fromEntries(tr.marks.map((m) => [m.request_id, m]));
        const use = Object.fromEntries(window.__benchUse.map((u) => [u.rid, u.i]));
        return { recs: ids.map((x) => ({ ...byId[x.rid], marks: marks[x.rid], backend_index: use[x.rid] })), transitions: merged.filter((m) => !ids.some((x) => x.rid === m.request_id)).length };
      }, measured);
      const recs = data.recs.map((r, k) => ({ run: k, ...r, backend_ref: runs[r.backend_index]?.request_id ?? null, items_expected: runs[k].items }));
      const ok = recs.filter((r) => r.outcome === 'applied' && ['submit', 'send', 'recv', 'list', 'visible'].every((f) => typeof r.marks?.[f] === 'number') && r.backend_ref === runs[r.run].request_id && r.items === runs[r.run].items);
      bad += recs.length - ok.length + (recs.length === runs.length ? 0 : 1) + errors.length;
      const col = (k) => ok.map((r) => r[k]);
      const stat = {};
      for (const k of ['input_to_visible_ms', 'submit_to_send_ms', 'round_trip_ms', 'recv_to_list_ms', 'list_to_visible_ms', 'backend_recv_ms', 'backend_search_ms', 'backend_serialize_ms', 'backend_ms', 'ipc_ms']) stat[k] = { p50: pct(col(k), 0.5), p95: pct(col(k), 0.95), n: col(k).length };
      result.sizes[key] = { n: backend[key].n, runs: recs.length, complete: ok.length, transitions_excluded: data.transitions, page_errors: errors, stat, backend_summary: backend[key].summary };
      fs.writeFileSync(path.join(out, `search-bench-${key}.json`), JSON.stringify({ key, n: backend[key].n, stat, runs: recs }, null, 2));
      console.log(`${key}: ${ok.length}/${recs.length} 完整；输入→首屏 P50 ${stat.input_to_visible_ms.p50} ms P95 ${stat.input_to_visible_ms.p95} ms；后端 P50 ${stat.backend_ms.p50} P95 ${stat.backend_ms.p95} ms`);
      await page.close();
    }
  } finally {
    await L.browser.close();
  }
  result.ok = bad === 0;
  fs.writeFileSync(path.join(out, 'search-bench-summary.json'), JSON.stringify(result, null, 2));
  process.exit(bad === 0 ? 0 : 1);
})();
