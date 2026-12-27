// 前端交互回归（R1–R4）。用法：VM_UI_DIST=<dist> node e2e/run.cjs [输出目录]
// 退出码：0 全部通过；1 有断言失败；2 浏览器或构建缺失（BLOCKED，不得当作通过）。
const fs = require('fs');
const path = require('path');
const { launch, newPage, pickFormat } = require('./harness.cjs');

const out = path.resolve(process.argv[2] || 'e2e-out');
fs.mkdirSync(out, { recursive: true });
const cases = [];
function add(id, ok, expected, actual, extra = {}) {
  cases.push({ id, status: ok ? 'PASS' : 'FAIL', expected, actual: typeof actual === 'string' ? actual : JSON.stringify(actual), kind: 'automated', ...extra });
  console.log(`[${ok ? 'PASS' : 'FAIL'}] ${id}: ${typeof actual === 'string' ? actual : JSON.stringify(actual)}`);
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function libState(page) {
  return page.evaluate(() => {
    const right = document.querySelector('section[aria-label="预览与截取"]');
    const btn = (re) => [...(right?.querySelectorAll('button') ?? [])].find((b) => re.test((b.getAttribute('aria-label') ?? '') + ' ' + (b.title ?? '') + ' ' + b.innerText));
    const v = right?.querySelector('video');
    const dis = (re) => { const b = btn(re); return b ? b.disabled : 'missing'; };
    return {
      time: right?.querySelector('.ctrl .mono')?.textContent?.trim(),
      playing: v ? !v.paused : null,
      src: v?.currentSrc ?? '',
      current: v?.currentTime ?? 0,
      disabled: { pause: dis(/暂停|播放（/), next: dis(/下一帧/), markIn: dis(/首帧（I）/), markOut: dis(/末帧（O）/), export: dis(/导出这段/) },
    };
  });
}
const allEnabled = (s) => Object.values(s.disabled).every((d) => d === false);
async function cardClick(page, i, opts) {
  await page.locator('.item[role=option] .cap').nth(i).click(opts);
}

async function r1(browser, fmt) {
  // 宽窗：打开 A，时长 00:33，五个按钮可用
  {
    const { page, errors } = await newPage(browser, fmt);
    await cardClick(page, 0);
    await page.waitForFunction(() => (document.querySelector('section[aria-label="预览与截取"] video')?.currentTime ?? 0) > 0.3, null, { timeout: 5000 }).catch(() => {});
    const s = await libState(page);
    add('R1.wide_duration_and_controls', /\/ 00:33$/.test(s.time ?? '') && allEnabled(s), '播放中总长 00:33，暂停/下一帧/I/O/导出这段均可用', s);
    await page.screenshot({ path: path.join(out, 'r1-library-wide.png') });
    // I/O 选 8–18 秒并导出这段：plan_export 的区间必须对应 A 的 8.000 与 18.000 秒（A 的时间基 1/90000）
    await page.evaluate(() => { const v = document.querySelector('section[aria-label="预览与截取"] video'); v.pause(); v.currentTime = 8.004; });
    await sleep(300);
    await page.locator('section[aria-label="预览与截取"] button[title*="首帧（I）"]').click().catch(() => {});
    await sleep(200);
    await page.evaluate(() => { const v = document.querySelector('section[aria-label="预览与截取"] video'); v.currentTime = 17.995; });
    await sleep(300);
    await page.locator('section[aria-label="预览与截取"] button[title*="末帧（O）"]').click().catch(() => {});
    await sleep(200);
    await page.locator('section[aria-label="预览与截取"] button', { hasText: '导出这段' }).click().catch(() => {});
    await sleep(400);
    const pe = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'plan_export').map((t) => t.args.req));
    const r = pe[pe.length - 1];
    add('R1.export_range_8_to_18', !!r && r.clip_id === 'clipA' && String(r.in_pts) === '720000' && String(r.out_pts) === '1620000',
      '导出请求 clip=A，in=720000（8.000 s），out=1620000（18.000 s，排他）', r ?? '无 plan_export 请求');
    add('R1.no_page_errors', errors.length === 0, '无脚本错误', errors.join(' | ') || '无');
    await page.close();
  }
  // 连续 A→B→A：第一次 A 的回包延迟，最终必须是第二次 A 的会话与时长
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.delay.clipA = [700, 0]; });
    await cardClick(page, 0);
    await sleep(100);
    await cardClick(page, 1);
    await sleep(100);
    await cardClick(page, 0);
    await sleep(1500);
    const s = await libState(page);
    const opens = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'open_clip').map((t) => [t.args.clipId, t.args.seq]));
    const lastSeq = opens[opens.length - 1][1];
    add('R1.stale_response_ABA', s.src.includes('clipA') && s.src.endsWith('s=' + lastSeq) && /\/ 00:33$/.test(s.time ?? '') && allEnabled(s),
      '迟到的第一次 A 回包被丢弃，画面与时长属于最后一次 A', { ...s, opens });
    await page.close();
  }
  // 加载失败：按钮禁用并显示错误；随后切回 A 恢复
  {
    const { page } = await newPage(browser, fmt);
    await cardClick(page, 3);
    await sleep(600);
    const bad = await libState(page);
    const overlay = await page.locator('section[aria-label="预览与截取"] .overlay').textContent().catch(() => '');
    await cardClick(page, 0);
    await page.waitForFunction(() => (document.querySelector('section[aria-label="预览与截取"] video')?.currentTime ?? 0) > 0.2, null, { timeout: 5000 }).catch(() => {});
    const ok = await libState(page);
    add('R1.load_failure_then_recover', Object.values(bad.disabled).every((d) => d === true) && /无法|失败/.test(overlay) && allEnabled(ok) && /\/ 00:33$/.test(ok.time ?? ''),
      '失败时五个按钮禁用并提示；切回 A 后恢复', { bad, overlay, ok });
    await page.close();
  }
  // 关闭「选中即播放」：选中后不播放，但时长和按钮可用
  {
    const { page } = await newPage(browser, fmt);
    await page.locator('label', { hasText: '选中即播放' }).locator('input').uncheck();
    await cardClick(page, 1);
    await sleep(900);
    const s = await libState(page);
    add('R1.autoplay_off', s.playing === false && /\/ 00:27$/.test(s.time ?? '') && allEnabled(s), '不自动播放；时长 00:27；按钮可用', s);
    await page.close();
  }
  // 窄窗右键播放：看得见暂停键且可用
  {
    const { page } = await newPage(browser, fmt, { width: 660, height: 640 });
    await cardClick(page, 0, { button: 'right' });
    await page.waitForFunction(() => (document.querySelector('section[aria-label="预览与截取"] video')?.currentTime ?? 0) > 0.2, null, { timeout: 5000 }).catch(() => {});
    const s = await libState(page);
    const visible = await page.locator('section[aria-label="预览与截取"] button[aria-label^="暂停"]').isVisible().catch(() => false);
    add('R1.narrow_right_click', visible && s.disabled.pause === false && /\/ 00:33$/.test(s.time ?? ''), '窄窗右键播放后暂停键可见可用', { ...s, visible });
    await page.screenshot({ path: path.join(out, 'r1-library-narrow.png') });
    await page.close();
  }
  // 原生 16:9 素材的原始比例标签
  {
    const { page } = await newPage(browser, fmt);
    await cardClick(page, 2);
    await sleep(700);
    const label = await page.locator('[aria-label="画面比例"] button').first().textContent();
    add('R8.native_16x9_label', /16:9/.test(label ?? '') && !/5:3/.test(label ?? ''), '1920×1080 素材标为「原始 16:9」', label);
    await page.close();
  }
}

async function openProject(page, pick = [0]) {
  for (const i of pick) await page.locator('button.pick').nth(i).click();
  await page.getByText('制作集锦', { exact: true }).first().click();
  await page.locator('.seg').first().waitFor();
}
async function fireClose(page) {
  await page.evaluate(() => {
    window.__trace.length = 0;
    const ev = Object.keys(window.__handlers).find((k) => k.includes('close-requested'));
    window.__handlers[ev]({ event: ev, id: 1, payload: null });
  });
  await sleep(250);
}
const cmds = (page) => page.evaluate(() => window.__trace.map((t) => t.cmd));

async function r2(browser, fmt) {
  const dlg = (page) => page.getByRole('alertdialog');
  // 取消：不销毁
  {
    const { page } = await newPage(browser, fmt);
    await openProject(page);
    await fireClose(page);
    await dlg(page).getByText('取消', { exact: true }).click();
    await sleep(350);
    const c = await cmds(page);
    add('R2.cancel_keeps_window', !c.includes('plugin:window|destroy'), '点「取消」留在原窗口，不发送 destroy', c);
    // Esc：不销毁
    await fireClose(page);
    await page.keyboard.press('Escape');
    await sleep(350);
    const c2 = await cmds(page);
    add('R2.esc_keeps_window', !c2.includes('plugin:window|destroy'), 'Esc 留在原窗口', c2);
    await page.close();
  }
  // 保存失败（磁盘满 / 路径不可写 / 保存期间有新编辑）：不销毁
  for (const [id, fail] of [
    ['R2.disk_full_keeps_window', { code: 'DISK_FULL', message: '模拟磁盘已满' }],
    ['R2.unwritable_keeps_window', { code: 'IO', message: '模拟路径不可写' }],
    ['R2.stale_save_keeps_window', { code: 'STALE_REVISION', message: '保存期间又有修改' }],
  ]) {
    const { page } = await newPage(browser, fmt);
    await openProject(page);
    await page.evaluate((f) => { window.__mock.saveFail = f; }, fail);
    await fireClose(page);
    await dlg(page).getByText('保存并退出', { exact: true }).click();
    await sleep(450);
    const c = await cmds(page);
    const dirtyShown = await page.locator('.center h2').textContent().catch(() => '');
    add(id, c.includes('save_project') && !c.includes('plugin:window|destroy'), '保存失败不销毁窗口，工程仍为未保存', { calls: c, title: dirtyShown });
    await page.close();
  }
  // 正常保存：带修订号保存成功后才销毁
  {
    const { page } = await newPage(browser, fmt);
    await openProject(page);
    await fireClose(page);
    await dlg(page).getByText('保存并退出', { exact: true }).click();
    await sleep(450);
    const tr = await page.evaluate(() => window.__trace.map((t) => [t.cmd, t.args]));
    const save = tr.find((t) => t[0] === 'save_project');
    const iS = tr.findIndex((t) => t[0] === 'save_project'), iD = tr.findIndex((t) => t[0] === 'plugin:window|destroy');
    add('R2.save_then_destroy', !!save && save[1].expectedRevision === 1 && iS >= 0 && iD > iS, '保存（带修订号 1）成功后才销毁', tr.map((t) => t[0]));
    await page.close();
  }
  // 放弃：需明确确认，确认后丢弃并销毁
  {
    const { page } = await newPage(browser, fmt);
    await openProject(page);
    await fireClose(page);
    const btn = dlg(page).getByText('不保存退出', { exact: true });
    const has = (await btn.count()) > 0;
    if (has) {
      await btn.click();
      await sleep(250);
      const mid = await cmds(page);
      await dlg(page).getByText('放弃修改并退出', { exact: true }).click().catch(() => {});
      await sleep(350);
      const c = await cmds(page);
      add('R2.discard_needs_confirm', !mid.includes('plugin:window|destroy') && c.includes('close_project') && c.includes('plugin:window|destroy'), '放弃需二次确认，确认后才丢弃并退出', { mid, c });
    } else add('R2.discard_needs_confirm', false, '三选弹窗含「不保存退出」', '弹窗没有放弃选项');
    await page.close();
  }
}

async function r3(browser, fmt) {
  // A 与 B 时间基不同：播 A 后选 B 设入点，不得把 A 的时间戳提交给 B
  {
    const { page } = await newPage(browser, fmt);
    await openProject(page, [0, 1]);
    await page.locator('.seg').first().dblclick();
    await page.waitForFunction(() => [...document.querySelectorAll('video')].some((v) => v.offsetParent && v.currentTime > 0.6), null, { timeout: 5000 }).catch(() => {});
    await page.locator('.seg').nth(1).click();
    await sleep(700);
    await page.getByText('I 设首帧', { exact: true }).click();
    await sleep(500);
    const tr = await page.evaluate(() => window.__trace.filter((t) => ['resolve_frame', 'apply_edit', 'open_clip'].includes(t.cmd)).map((t) => ({ cmd: t.cmd, args: t.args })));
    const edits = tr.filter((t) => t.cmd === 'apply_edit' && t.args.edit.segment_id === 's2');
    const ok = edits.length > 0 && edits.every((e) => {
      const i = tr.indexOf(e);
      const rf = tr.slice(0, i).reverse().find((t) => t.cmd === 'resolve_frame');
      return rf && rf.args.clipId === 'clipB' && Number(e.args.edit.in_pts) % 1000 === 0 && typeof e.args.edit.in_pts === 'string';
    });
    add('R3.select_B_marks_B', ok, '对 B（s2）的入点来自 B 的帧定位（1/60000 网格），时间戳以字符串提交', tr);
    await page.screenshot({ path: path.join(out, 'r3-workbench.png') });
    await page.close();
  }
  // 慢回包：A 的帧定位还没回来就切到 B → 丢弃旧结果，不提交任何区间
  {
    const { page } = await newPage(browser, fmt);
    await openProject(page, [0, 1]);
    await page.locator('.seg').first().dblclick();
    await sleep(800);
    await page.evaluate(() => { window.__mock.resolveDelay.clipA = 700; });
    await page.locator('.seg').first().click();
    await sleep(300);
    await page.getByText('I 设首帧', { exact: true }).click();
    await sleep(80);
    await page.locator('.seg').nth(1).click();
    await sleep(1200);
    const edits = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'apply_edit').map((t) => t.args.edit));
    add('R3.slow_resolve_discarded', edits.length === 0, '等待帧定位期间换了选中段 → 不提交', edits);
    await page.close();
  }
  // 拆分只在选中段与播放段一致时可用
  {
    const { page } = await newPage(browser, fmt);
    await openProject(page, [0, 1]);
    await page.locator('.seg').first().dblclick();
    await sleep(900);
    await page.locator('.seg').nth(1).click();
    await sleep(700);
    await page.evaluate(() => { const v = [...document.querySelectorAll('video')].find((x) => x.offsetParent); v.pause(); v.currentTime = 3.5; });
    await sleep(300);
    await page.getByText('在播放头拆分').click().catch(() => {});
    await sleep(300);
    const edits = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'apply_edit').map((t) => t.args.edit));
    const sp = edits.find((e) => e.op === 'split');
    add('R3.split_uses_selected_media', !!sp && sp.segment_id === 's2' && Number(sp.at_pts) % 1000 === 0 && Math.abs(Number(sp.at_pts) - 210000) <= 1000, '拆分落在 B（s2）的 3.5 秒处（B 时间基）', edits);
    await page.close();
  }
}

async function r4(browser, fmt) {
  // 素材库播放中进入工程：隐藏的素材库停止播放，最多一个播放器在走
  {
    const { page } = await newPage(browser, fmt);
    await cardClick(page, 0);
    await page.waitForFunction(() => (document.querySelector('section[aria-label="预览与截取"] video')?.currentTime ?? 0) > 0.3, null, { timeout: 5000 }).catch(() => {});
    await page.locator('button.pick').first().click();
    await page.getByText('制作集锦', { exact: true }).first().click();
    await page.locator('.seg').first().dblclick();
    await sleep(1200);
    const vids = await page.evaluate(() => [...document.querySelectorAll('video')].map((v) => ({ visible: !!v.offsetParent, paused: v.paused, t: v.currentTime })));
    const hiddenPlaying = vids.filter((v) => !v.visible && !v.paused).length;
    const playing = vids.filter((v) => !v.paused).length;
    add('R4.hidden_library_paused', hiddenPlaying === 0 && playing <= 1, '隐藏的素材库不播放；同时最多一个播放器', vids);
    // 模板、设置页也不得有播放
    await page.locator('nav button', { hasText: '模板' }).click();
    await sleep(500);
    const v2 = await page.evaluate(() => [...document.querySelectorAll('video')].filter((v) => !v.paused).length);
    add('R4.no_playback_on_templates', v2 === 0, '模板页没有播放中的视频', v2);
    await page.close();
  }
  // 1 秒单段：到排他出点暂停，不再走时
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.projectOverride = (media, timeline) => ({ media, timeline: timeline.map((s) => ({ ...s, out_pts: 90000 })) }); });
    await openProject(page, [0]);
    await page.locator('.seg').first().dblclick();
    await sleep(2200);
    const vids = await page.evaluate(() => [...document.querySelectorAll('video')].map((v) => ({ visible: !!v.offsetParent, paused: v.paused, t: v.currentTime })));
    const v = vids.find((x) => x.visible);
    add('R4.timeline_stops_at_out', !!v && v.paused && v.t <= 1.06, '1 秒单段到 1.000 秒停止（容差 1 帧+渲染），不越界播放', vids);
    await page.screenshot({ path: path.join(out, 'r4-timeline-end.png') });
    await page.close();
  }
}

async function r5(browser, fmt) {
  // 接缝短预览：前段最后 1 秒 → 后段开头 1 秒，到点即停
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.projectOverride = (media, timeline) => ({ media, timeline: [{ ...timeline[0], out_pts: 270000 }, { ...timeline[1], out_pts: 180000 }] }); });
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(1).hover();
    await page.locator('.seg').nth(1).locator('button.seam').click();
    await sleep(3200);
    const st = await page.evaluate(() => { const v = [...document.querySelectorAll('video')].find((x) => x.offsetParent); return { src: v.currentSrc, paused: v.paused, t: v.currentTime, head: document.querySelector('.center .mono')?.textContent }; });
    add('R4.seam_preview_stops', st.paused && st.src.includes('clipB') && st.t >= 0.9 && st.t <= 1.06, '接缝预览播到后段 1.000 秒即停', st);
    await page.close();
  }
  // UI-02：先高亮 A 再单击 B，Delete 只针对 B；搜索框里的 Delete 只编辑文字
  {
    const { page } = await newPage(browser, fmt);
    await cardClick(page, 0);
    await sleep(200);
    await cardClick(page, 1);
    await page.locator('.list[role=listbox]').focus();
    await page.keyboard.press('Delete');
    await sleep(400);
    const items = await page.getByRole('alertdialog').locator('li').allTextContents().catch(() => []);
    const plans = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'plan_files').map((t) => t.args.clipIds));
    await page.getByRole('alertdialog').getByText('取消', { exact: true }).click().catch(() => {});
    await sleep(200);
    const applied = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'apply_files').length);
    add('UI-02.delete_targets_highlight_only', plans.length === 1 && plans[0].length === 1 && plans[0][0] === 'clipB' && items.length === 1 && /校准 B/.test(items[0]) && applied === 0,
      'Delete 的确认名单只有 B（由操作快照生成）；取消后零改动', { plans, items, applied });
    await page.locator('input[aria-label="搜索素材"]').fill('三杀');
    await page.locator('input[aria-label="搜索素材"]').press('Delete');
    await sleep(300);
    const plans2 = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'plan_files').length);
    add('UI-02.search_delete_edits_text', plans2 === 1, '搜索框里按 Delete 不触发删除', plans2);
    await page.close();
  }
}

async function r7(browser, fmt) {
  // 自动保存失败必须可见
  {
    const { page } = await newPage(browser, fmt);
    await openProject(page, [0]);
    await page.evaluate(() => { window.__mock.autosaveFail = true; });
    await page.getByRole('button', { name: /锁定/ }).first().click().catch(() => {});
    await page.locator('.seg').first().click();
    await sleep(300);
    await page.getByText('锁定', { exact: false }).first().click().catch(() => {});
    await sleep(400);
    const txt = await page.locator('.center .err').allTextContents();
    add('R7.autosave_error_visible', txt.some((t) => t.includes('自动保存失败')), '自动保存失败时工作台显示错误', txt);
    await page.close();
  }
  // 打开工程发现更新的自动保存：给出恢复 / 保留原版 / 稍后处理
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.recovery = { autosave_path: 'x', autosave_ms: 2, file_ms: 1, segments: 3 }; });
    await openProject(page, [0]);
    const btns = await page.locator('.center .warn button').allTextContents();
    await page.getByText('恢复草稿', { exact: true }).click().catch(() => {});
    await sleep(300);
    const calls = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'resolve_recovery').map((t) => t.args.action));
    const gone = (await page.locator('.center .warn button', { hasText: '恢复草稿' }).count()) === 0;
    add('R7.recovery_choices', btns.join('|') === '恢复草稿|保留原版|稍后处理' && calls[0] === 'restore' && gone, '三种选择；点「恢复草稿」后发送 restore 并收起提示', { btns, calls, gone });
    await page.close();
  }
}

(async () => {
  const L = await launch();
  if (L.error) {
    cases.push({ id: 'E2E.browser', status: 'BLOCKED', expected: '可用的 Chromium/Edge', actual: L.error, kind: 'environment' });
    fs.writeFileSync(path.join(out, 'e2e-results.json'), JSON.stringify({ cases }, null, 2));
    console.log('BLOCKED:', L.error);
    process.exit(2);
  }
  const browser = L.browser;
  const fmt = await pickFormat(browser);
  try {
    for (const [name, fn] of [['r1', r1], ['r2', r2], ['r3', r3], ['r4', r4], ['r5', r5], ['r7', r7]]) {
      try {
        await fn(browser, fmt);
      } catch (e) {
        add(`${name.toUpperCase()}.script`, false, '测试脚本完整执行', String(e.message).split('\n')[0]);
      }
    }
  } finally {
    await browser.close();
  }
  const fail = cases.filter((c) => c.status !== 'PASS').length;
  fs.writeFileSync(path.join(out, 'e2e-results.json'), JSON.stringify({ format: fmt, dist: process.env.VM_UI_DIST ?? 'dist', cases }, null, 2));
  console.log(`结果：PASS ${cases.length - fail} / FAIL ${fail}`);
  process.exit(fail ? 1 : 0);
})();
