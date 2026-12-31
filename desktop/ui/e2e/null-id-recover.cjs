// 第七轮 B：空素材 ID 的新脚本（与第三轮 independent-r3.cjs 的 S4.new_path_no_id 历史对照并存，不替代它）。
// 拒绝：空 ID 片段不播放、不能设入出点、不能导出；提示重试：后端再次返回空 ID 时不报成功、保留「登记并重连 / 重新选择」；
// 补齐：登记得到合法 ID 后播放、入出点、导出全部恢复，导出请求带工程 ID。
// 用法：VM_UI_DIST=<dist> node e2e/null-id-recover.cjs <输出目录>；退出码 0 通过 / 1 失败 / 2 浏览器缺失（BLOCKED）。
const fs = require('fs');
const path = require('path');
const { launch, newPage, pickFormat } = require('./harness.cjs');
const out = path.resolve(process.argv[2] || 'null-id-out');
fs.mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

(async () => {
  const L = await launch();
  if (L.error) { console.log('BLOCKED:', L.error); process.exit(2); }
  const fmt = await pickFormat(L.browser);
  const steps = [];
  let ok = false;
  try {
    const { page, errors } = await newPage(L.browser, fmt);
    await page.evaluate(() => { window.__mock.nullClipIdx = [1]; window.__mock.reconnectNullId = true; });
    for (const i of [0, 1]) await page.locator('button.pick').nth(i).click();
    await page.getByText('制作集锦', { exact: true }).first().click();
    await page.locator('.seg').first().waitFor();
    const snap = (name) => page.evaluate((name) => {
      const btn = (t) => [...document.querySelectorAll('button')].find((x) => x.innerText.trim() === t || x.innerText.includes(t));
      const exp = [...document.querySelectorAll('section[aria-label="成片预览"] button')].find((x) => x.innerText.trim() === '导出');
      return {
        name,
        opens: window.__trace.filter((x) => x.cmd === 'open_clip').map((x) => x.args.clipId),
        plans: window.__trace.filter((x) => x.cmd === 'plan_export').length,
        reconnects: window.__trace.filter((x) => x.cmd === 'reconnect_media').length,
        inDisabled: btn('I 设首帧')?.disabled ?? 'missing',
        exportDisabled: exp ? exp.disabled : 'missing',
        retryButtons: [...document.querySelectorAll('section[aria-label="属性"] button')].filter((b) => /登记并重连|重新选择/.test(b.innerText)).length,
        toast: document.querySelector('.toasts')?.innerText ?? '',
      };
    }, name);
    // 1) 拒绝
    await page.locator('.seg').nth(1).click(); await sleep(500);
    await page.evaluate(() => (window.__trace.length = 0));
    await page.locator('section[aria-label="成片预览"] button', { hasText: '导出' }).last().click({ timeout: 800 }).catch(() => {});
    await sleep(300);
    const s1 = await snap('reject');
    s1.ok = s1.opens.length === 0 && s1.plans === 0 && s1.inDisabled === true && s1.exportDisabled === true && s1.retryButtons >= 2;
    steps.push(s1);
    // 2) 提示重试：后端再次返回空 ID
    await page.locator('section[aria-label="属性"] button', { hasText: '登记并重连' }).click().catch(() => {}); await sleep(900);
    const s2 = await snap('retry_prompt');
    s2.ok = s2.reconnects === 1 && s2.opens.length === 0 && s2.inDisabled === true && s2.exportDisabled === true && s2.retryButtons >= 2 && !/已重新连接/.test(s2.toast) && /还没登记/.test(s2.toast);
    steps.push(s2);
    // 3) 补齐合法 ID 后恢复
    await page.evaluate(() => { window.__mock.reconnectNullId = false; window.__mock.reconnectClipId = 'clipB'; });
    await page.locator('section[aria-label="属性"] button', { hasText: '登记并重连' }).click().catch(() => {}); await sleep(1000);
    const s3 = await snap('filled');
    await page.locator('section[aria-label="成片预览"] button', { hasText: '导出' }).last().click({ timeout: 1500 }).catch(() => {});
    await sleep(500);
    const pe = await page.evaluate(() => window.__trace.filter((x) => x.cmd === 'plan_export').map((x) => x.args.req));
    s3.planReq = pe[pe.length - 1] ?? null;
    s3.ok = s3.reconnects === 2 && s3.opens.includes('clipB') && s3.inDisabled === false && s3.exportDisabled === false && s3.retryButtons === 0 && !!s3.planReq && !!s3.planReq.project_id;
    steps.push(s3);
    steps.push({ name: 'page_errors', ok: errors.length === 0, errors });
    ok = steps.every((s) => s.ok);
    await page.close();
  } finally {
    await L.browser.close();
  }
  fs.writeFileSync(path.join(out, 'null-id-recover.json'), JSON.stringify({ ok, steps }, null, 2));
  for (const s of steps) console.log(`[${s.ok ? 'PASS' : 'FAIL'}] ${s.name}: ${JSON.stringify(s)}`);
  process.exit(ok ? 0 : 1);
})().catch((e) => { console.error(e); process.exit(1); });
