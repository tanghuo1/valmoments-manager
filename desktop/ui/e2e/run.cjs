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

async function s2(browser, fmt) {
  // 稍后处理：提示收起，但草稿仍在「待恢复的草稿」里，可再次进入并重新显示恢复选择
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => {
    window.__mock.recovery = { key: 'p1-1-0', error: null, autosave_path: 'x', autosave_ms: 2, file_ms: 1, segments: 3 };
    window.__mock.pendingList = [{ id: 'p1', key: 'p1-1-0', name: '测试工程 1', autosave_ms: 2, saved_path: null, segments: 3, pending: true, readable: true }];
  });
  await openProject(page, [0]);
  await page.getByText('稍后处理', { exact: true }).click();
  await sleep(400);
  const gone = (await page.locator('.center .warn button', { hasText: '恢复草稿' }).count()) === 0;
  const entry = page.locator('section[aria-label="素材"] button.pend');
  const listed = await entry.count();
  await entry.first().click().catch(() => {});
  await sleep(400);
  const calls = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'reopen_pending').map((t) => t.args.key));
  const back = (await page.locator('.center .warn button', { hasText: '恢复草稿' }).count()) === 1;
  add('S2.later_keeps_pending_reenter', gone && listed === 1 && calls.join() === 'p1-1-0' && back, '「稍后处理」后草稿仍列在待恢复草稿里；点它重新出现恢复选择', { gone, listed, calls, back });
  await page.close();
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

// ---------------- S1：离线/已变更片段被选中时，任何命令都不得落到上一段
async function wbState(page) {
  return page.evaluate(() => {
    const segs = [...document.querySelectorAll('.segs .seg')];
    const props = document.querySelector('section[aria-label="属性"]');
    return {
      selected: segs.map((e, i) => (e.classList.contains('sel') ? i : -1)).filter((i) => i >= 0),
      reconnect: [...(props?.querySelectorAll('button') ?? [])].filter((b) => b.innerText.includes('重新连接') && b.offsetWidth).length,
      ioDisabled: [...(props?.querySelectorAll('button') ?? [])].filter((b) => /设首帧|设末帧|拆分/.test(b.innerText)).map((b) => b.disabled),
      propsName: props?.querySelector('.ellipsis')?.textContent ?? '',
      src: document.querySelector('section[aria-label="成片预览"] video')?.currentSrc ?? '',
    };
  });
}
const edits = (page) => page.evaluate(() => window.__trace.filter((t) => t.cmd === 'apply_edit').map((t) => t.args.edit));
const opens = (page) => page.evaluate(() => window.__trace.filter((t) => t.cmd === 'open_clip').map((t) => t.args.clipId));
const timelineIds = (page) => page.evaluate(() => [...document.querySelectorAll('.segs .seg')].map((e) => e.getAttribute('aria-label')));

async function s1(browser, fmt) {
  for (const kind of ['offline', 'changed']) {
    const { page } = await newPage(browser, fmt);
    await page.evaluate((k) => { window.__mock[k + 'Idx'] = [1]; }, kind);
    await openProject(page, [0, 1]);
    const seg = page.locator('.seg');
    await seg.nth(0).click(); await sleep(500);
    await seg.nth(1).click(); await sleep(300);
    const st = await wbState(page);
    await page.screenshot({ path: path.join(out, `s1-${kind}.png`) });
    await page.evaluate(() => (window.__trace.length = 0));
    await page.keyboard.press('Delete'); await sleep(300);
    const sent = await edits(page);
    const tl = await timelineIds(page);
    add(`S1.${kind}_B_selected_delete`, st.selected.join() === '1' && st.reconnect === 1 && st.ioDisabled.every((d) => d) &&
      sent.length === 1 && sent[0].op === 'remove' && sent[0].segment_id === 's2' && tl.length === 1 && /^第 1 段/.test(tl[0]),
      `A→${kind === 'offline' ? '离线' : '已变更'} B：B 被选中、可重新连接、I/O 与拆分禁用；Delete 只移除 s2，工程只剩 A`, { st, sent, tl });
    await page.close();
  }
  // 首段离线：选中首段不打开播放；Delete 只移除 s1
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.offlineIdx = [0]; });
    await openProject(page, [0, 1]);
    await page.evaluate(() => (window.__trace.length = 0));
    await page.locator('.seg').nth(0).click(); await sleep(300);
    const st = await wbState(page); const op = await opens(page);
    await page.keyboard.press('Delete'); await sleep(300);
    const sent = await edits(page);
    add('S1.first_offline', st.selected.join() === '0' && op.length === 0 && st.reconnect === 1 && sent.length === 1 && sent[0].segment_id === 's1',
      '首段离线：选中、不打开、可重连；Delete 只移除 s1', { st, op, sent });
    await page.close();
  }
  // 整条离线：逐段点选都不打开；播放键不打开任何素材
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.offlineIdx = [0, 1, 2]; });
    await openProject(page, [0, 1, 2]);
    await page.evaluate(() => (window.__trace.length = 0));
    for (const i of [0, 1, 2]) { await page.locator('.seg').nth(i).click(); await sleep(150); }
    const st = await wbState(page);
    await page.locator('section[aria-label="成片预览"] button', { hasText: '播放' }).first().click(); await sleep(300);
    const op = await opens(page);
    add('S1.all_offline', st.selected.join() === '2' && op.length === 0 && st.reconnect === 1, '整条离线：选择跟随点击，不打开任何素材', { st, op });
    await page.close();
  }
  // A 的慢回调追上已选中的 B：结果必须作废，选择与画面停在 B
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.offlineIdx = [1]; window.__mock.delay.clipA = [900]; });
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(0).click(); await sleep(80);
    await page.locator('.seg').nth(1).click(); await sleep(1500);
    const st = await wbState(page);
    await page.evaluate(() => (window.__trace.length = 0));
    await page.keyboard.press('KeyI'); await sleep(200);
    await page.keyboard.press('Delete'); await sleep(300);
    const sent = await edits(page);
    add('S1.slow_A_after_B', st.selected.join() === '1' && !st.src.includes('clipA') && sent.length === 1 && sent[0].op === 'remove' && sent[0].segment_id === 's2',
      'A 的迟到回包不显示、不改选择；I 不发命令，Delete 只移除 s2', { st, sent });
    await page.close();
  }
  // 键盘切换选择：↓ 从 A 移到离线 B，Delete 只移除 B
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.offlineIdx = [1]; });
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(0).click(); await sleep(400);
    await page.keyboard.press('ArrowDown'); await sleep(200);
    const st = await wbState(page);
    await page.evaluate(() => (window.__trace.length = 0));
    await page.keyboard.press('Delete'); await sleep(300);
    const sent = await edits(page);
    add('S1.keyboard_select', st.selected.join() === '1' && sent.length === 1 && sent[0].segment_id === 's2', '↓ 选中下一段（离线），Delete 只移除它', { st, sent });
    await page.close();
  }
  // 撤销后重选：移除 B → Ctrl+Z 恢复 → 没有选择时 Delete 不发命令 → 重新点 B 再删
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.offlineIdx = [1]; });
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(1).click(); await sleep(200);
    await page.keyboard.press('Delete'); await sleep(300);
    await page.keyboard.press('Control+KeyZ'); await sleep(300);
    const tl1 = await timelineIds(page);
    await page.evaluate(() => (window.__trace.length = 0));
    await page.keyboard.press('Delete'); await sleep(200);
    const none = await edits(page);
    await page.locator('.seg').nth(1).click(); await sleep(200);
    await page.keyboard.press('Delete'); await sleep(300);
    const sent = await edits(page);
    const tl = await timelineIds(page);
    add('S1.undo_then_reselect', tl1.length === 2 && none.length === 0 && sent.length === 1 && sent[0].segment_id === 's2' && tl.length === 1 && /^第 1 段/.test(tl[0]),
      '撤销后选择已清空，Delete 不发命令；重选 B 后只移除 B', { tl1, none, sent, tl });
    await page.close();
  }
  // 切换工程后按 Delete：旧选择失效，不发命令
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.cleanProjects = true; window.__mock.offlineIdx = [1]; });
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(1).click(); await sleep(200);
    await page.locator('nav button, .nav button, header button', { hasText: '素材库' }).first().click().catch(() => {});
    await sleep(300);
    await page.getByText('制作集锦', { exact: true }).first().click().catch(() => {});
    await page.locator('.seg').first().waitFor().catch(() => {});
    await sleep(300);
    const pid = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'new_project').length);
    await page.evaluate(() => (window.__trace.length = 0));
    await page.keyboard.press('Delete'); await sleep(250);
    const sent = await edits(page);
    add('S1.switch_project_then_delete', pid === 2 && sent.length === 0, '换到新工程后旧选择作废，Delete 不发任何命令', { new_projects: pid, sent });
    await page.close();
  }
  // 重新连接成功：B 变为可播放并显示；Delete 只移除 B
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.offlineIdx = [1]; window.__mock.dialogPath = 'D:/新位置/校准 B.mp4'; });
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(1).click(); await sleep(200);
    await page.evaluate(() => (window.__trace.length = 0));
    await page.locator('section[aria-label="属性"] button', { hasText: '重新连接' }).click(); await sleep(900);
    const st = await wbState(page);
    const rc = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'reconnect_media').map((t) => t.args.mediaId));
    const op = await opens(page);
    await page.evaluate(() => (window.__trace.length = 0));
    await page.keyboard.press('Delete'); await sleep(300);
    const sent = await edits(page);
    add('S1.reconnect_then_delete', rc.join() === 'm2' && st.reconnect === 0 && op.includes('clipB') && st.selected.join() === '1' &&
      sent.length === 1 && sent[0].segment_id === 's2', '重连 B 后 B 保持选中并开始显示；Delete 只移除 B', { rc, st, op, sent });
    await page.close();
  }
}

// ---------------- S9：替换为预览片段 = 一次编辑、一次撤销
async function s9(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await openProject(page, [0, 1]);
  await page.locator('nav button, .nav button, header button', { hasText: '素材库' }).first().click().catch(() => {});
  await sleep(300);
  await cardClick(page, 2); await sleep(500);
  await page.locator('nav button, .nav button, header button', { hasText: '工程' }).first().click().catch(() => {});
  await page.locator('.seg').first().waitFor();
  await page.locator('.seg').nth(0).click(); await sleep(400);
  await page.evaluate(() => (window.__trace.length = 0));
  await page.locator('section[aria-label="属性"] button', { hasText: '替换为预览片段' }).click(); await sleep(500);
  const calls = await page.evaluate(() => window.__trace.filter((t) => ['add_to_project', 'apply_edit', 'replace_segment'].includes(t.cmd)).map((t) => t.cmd));
  const after = await page.evaluate(() => document.querySelector('.segs .seg')?.innerText ?? '');
  const n1 = (await timelineIds(page)).length;
  await page.keyboard.press('Control+KeyZ'); await sleep(300);
  const undone = await page.evaluate(() => document.querySelector('.segs .seg')?.innerText ?? '');
  const n2 = (await timelineIds(page)).length;
  await page.keyboard.press('Control+KeyY'); await sleep(300);
  const redone = await page.evaluate(() => document.querySelector('.segs .seg')?.innerText ?? '');
  add('S9.replace_one_undo', calls.join() === 'replace_segment' && /16比9/.test(after) && n1 === 2 && /校准 A/.test(undone) && n2 === 2 && /16比9/.test(redone),
    '替换只发一次后端编辑；撤销一次回到 A，重做一次回到新素材，片段数始终为 2', { calls, after, undone, redone, n1, n2 });
  await page.close();
}

// ---------------- T1：同一工程有未保存修改时恢复旧草稿，先确认；取消不发命令；确认后带修订号，提示当前编辑已另存
async function t1(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => {
    window.__mock.recovery = { key: 'p1-1-0', error: null, autosave_path: 'x', autosave_ms: 2, file_ms: 1, segments: 3 };
    window.__mock.pendingList = [{ id: 'p1', key: 'p1-1-0', name: '测试工程 1', autosave_ms: 2, saved_path: null, segments: 3, pending: true, readable: true }];
  });
  await openProject(page, [0, 1]);
  await page.getByText('稍后处理', { exact: true }).click();
  await page.locator('.seg').nth(1).click(); await sleep(450);
  await page.keyboard.press('Delete'); await sleep(400);
  await page.locator('section[aria-label="素材"] button.pend').first().click(); await sleep(350);
  await page.getByText('恢复草稿', { exact: true }).click(); await sleep(300);
  const dlg1 = await page.locator('[role="alertdialog"]').innerText().catch(() => '');
  await page.getByRole('button', { name: '取消' }).click().catch(() => {}); await sleep(250);
  const afterCancel = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'resolve_recovery' && t.args.action === 'restore').length);
  const rev = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'apply_edit').length);
  await page.getByText('恢复草稿', { exact: true }).click(); await sleep(300);
  await page.getByRole('button', { name: '另存当前并恢复' }).click().catch(() => {}); await sleep(400);
  const calls = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'resolve_recovery' && t.args.action === 'restore').map((t) => t.args.expectedRevision));
  const toast = await page.locator('.toasts').innerText().catch(() => '');
  add('T1.restore_confirm_dirty', /另存/.test(dlg1) && afterCancel === 0 && calls.length === 1 && calls[0] === 1 + rev && /另存/.test(toast),
    '有未保存修改时先确认（另存当前并恢复 / 取消）；取消不发命令；确认后带当前修订号恢复，并提示当前编辑已另存', { dlg1, afterCancel, calls, toast });
  await page.close();
}

// ---------------- T3：素材不在库里 → 「登记并重连」；后端异常返回空 ID 时不伪报成功、入口保留
async function t3(browser, fmt) {
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { window.__mock.nullClipIdx = [1]; });
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(1).click(); await sleep(400);
    const btn = page.locator('section[aria-label="属性"] button', { hasText: '登记并重连' });
    const shown = await btn.count();
    await page.evaluate(() => (window.__trace.length = 0));
    await btn.click().catch(() => {}); await sleep(900);
    const st = await page.evaluate(() => ({
      cmds: window.__trace.filter((x) => ['reconnect_media', 'open_clip'].includes(x.cmd)).map((x) => x.cmd + ':' + (x.args.clipId ?? x.args.newPath ?? '')),
      inDisabled: [...document.querySelectorAll('button')].find((x) => x.innerText.includes('I 设首帧'))?.disabled,
      left: [...document.querySelectorAll('section[aria-label="属性"] button')].filter((b) => b.innerText.includes('登记并重连')).length,
    }));
    add('T3.register_and_reconnect', shown === 1 && st.cmds[0]?.startsWith('reconnect_media:') && st.cmds.includes('open_clip:clipB') && st.inDisabled === false && st.left === 0,
      '不在素材库的片段显示「登记并重连」；登记后打开新 ID 播放，I/O 可用，入口消失', { shown, ...st });
    await page.close();
  }
  {
    const { page } = await newPage(browser, fmt);
    await page.evaluate(() => { const M = window.__mock; M.offlineIdx = [1]; M.dialogPath = 'D:/新位置/校准 B.mp4'; M.reconnectNullId = true; });
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(1).click(); await sleep(400);
    await page.locator('section[aria-label="属性"] button', { hasText: '重新连接' }).click().catch(() => {}); await sleep(900);
    const st = await page.evaluate(() => ({
      opened: window.__trace.filter((x) => x.cmd === 'open_clip').length,
      inDisabled: [...document.querySelectorAll('button')].find((x) => x.innerText.includes('I 设首帧'))?.disabled,
      retry: [...document.querySelectorAll('section[aria-label="属性"] button')].filter((b) => /登记并重连|重新选择/.test(b.innerText)).length,
      toast: document.querySelector('.toasts')?.innerText ?? '',
    }));
    add('T3.null_id_fallback', st.opened === 0 && st.inDisabled === true && st.retry >= 2 && !/已重新连接/.test(st.toast) && /还没登记/.test(st.toast),
      '后端异常返回空 ID：不提示成功、不播放、I/O 禁用，保留「登记并重连 / 重新选择」', st);
    await page.close();
  }
}

// ---------------- U2：只读（草稿未能归档）时一切原位写入都被拦下，原因一致；可重试归档或另存为新工程
async function u2(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => { window.__mock.readOnly = '工程只读：测试原因。可以重试归档，或另存为新工程'; window.__mock.archiveStillFails = true; });
  await openProject(page, [0, 1]);
  await page.locator('.seg').nth(1).click(); await sleep(400);
  await page.evaluate(() => (window.__trace.length = 0));
  const saveBtn = page.getByRole('button', { name: '保存', exact: true }).first();
  const st = { saveDisabled: await saveBtn.isDisabled(), banner: await page.locator('[role="alert"]').innerText().catch(() => '') };
  await page.keyboard.press('Control+s'); await sleep(300);
  await page.keyboard.press('Delete'); await sleep(300);
  await page.keyboard.press('Control+z'); await sleep(300);
  st.toast = await page.locator('.toasts').innerText().catch(() => '');
  st.propsDisabled = await page.evaluate(() => [...document.querySelectorAll('section[aria-label="属性"] button')].filter((b) => /移除|拆分|替换|锁定|首帧|末帧/.test(b.innerText)).every((b) => b.disabled));
  st.writes = await page.evaluate(() => window.__trace.filter((t) => ['save_project', 'apply_edit', 'undo_project', 'redo_project', 'reconnect_media', 'replace_segment'].includes(t.cmd)).map((t) => t.cmd));
  // 重试归档：仍失败 → 保持只读；修好后 → 解除只读，保存可用
  await page.getByRole('button', { name: '重试归档' }).click(); await sleep(350);
  st.stillRo = await saveBtn.isDisabled();
  await page.evaluate(() => { window.__mock.archiveStillFails = false; });
  await page.getByRole('button', { name: '重试归档' }).click(); await sleep(350);
  st.afterFix = await saveBtn.isEnabled();
  st.retries = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'resolve_recovery' && t.args.action === 'retry_archive').length);
  add('U2.read_only_blocks_writes', st.saveDisabled && /测试原因/.test(st.banner) && /重试归档/.test(st.banner) && /另存为新工程/.test(st.banner) && /只读/.test(st.toast) && st.propsDisabled && st.writes.length === 0 && st.stillRo && st.afterFix && st.retries === 2,
    '只读时保存按钮、Ctrl+S、Delete、撤销、属性操作都不发写入命令，原因与后端一致；重试归档失败保持只读，成功后才可保存', st);
  await page.close();
}

// ---------------- U3：来源未核对的素材 → 导出禁用、不发 plan_export；确认来源（登记所选文件）后才可导出
async function u3(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => { window.__mock.nullClipIdx = [1]; });
  await openProject(page, [0, 1]);
  await page.evaluate(() => (window.__trace.length = 0));
  const exp = page.getByRole('button', { name: '导出', exact: true }).last();
  const st = { exportDisabled: await exp.isDisabled(), list: await page.getByText('来源还没核对').count() };
  await exp.click({ force: true }).catch(() => {}); await sleep(300);
  st.planBefore = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'plan_export').length);
  await page.getByRole('button', { name: '确认来源' }).first().click(); await sleep(700);
  st.cmds = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'reconnect_media').map((t) => t.args.newPath));
  st.exportAfter = await exp.isEnabled();
  st.listAfter = await page.getByText('来源还没核对').count();
  add('U3.unverified_blocks_export', st.exportDisabled && st.list === 1 && st.planBefore === 0 && st.cmds.length === 1 && st.exportAfter && st.listAfter === 0,
    '来源未核对：导出禁用、不发 plan_export，列出待核对素材；确认来源（登记所选文件）后才能导出', st);
  await page.close();
}


// ---------------- V1：恢复的草稿对不上原文件 → 保存禁用、Ctrl+S 不发保存，显示原因与「另存为新工程」
async function v1(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => { window.__mock.conflict = '原路径上的文件已是另一个工程（v1-b）。为免覆盖，草稿不会保存回原位置；可以另存为新工程，草稿仍保留'; });
  await openProject(page, [0, 1]);
  await page.evaluate(() => (window.__trace.length = 0));
  const saveBtn = page.getByRole('button', { name: '保存', exact: true }).first();
  const st = { saveDisabled: await saveBtn.isDisabled(), banner: await page.locator('[data-testid="conflict"]').innerText().catch(() => '') };
  await page.keyboard.press('Control+s'); await sleep(300);
  st.saves = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'save_project').length);
  st.toast = await page.locator('.toasts').innerText().catch(() => '');
  // 冲突时仍可继续编辑（自动保存的草稿保留），导出不受影响
  st.exportEnabled = await page.getByRole('button', { name: '导出', exact: true }).last().isEnabled();
  add('V1.conflict_blocks_overwrite', st.saveDisabled && /另一个工程/.test(st.banner) && /另存为新工程/.test(st.banner) && st.saves === 0 && /另一个工程/.test(st.toast) && st.exportEnabled,
    '草稿对不上原路径上的文件：保存按钮禁用、Ctrl+S 不发保存，提示原因并提供另存为新工程；导出仍可用', st);
  await page.close();
}

// ---------------- V3：确认只对当时展示的候选文件有效：前端只回传后端给出的凭据，文件再变就再确认
async function v3(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => {
    window.__mock.nullClipIdx = [1];
    window.__mock.staleScript = [{ token: 't1', msg: '素材库里「B」记录的是另一个文件' }, { token: 't2', msg: '「C」在确认之后又变了' }];
  });
  await openProject(page, [0, 1]);
  await page.evaluate(() => (window.__trace.length = 0));
  await page.getByRole('button', { name: '确认来源' }).first().click(); await sleep(400);
  const st = { dlg1: await page.getByText('记录的是另一个文件').count() };
  await page.getByRole('button', { name: '使用磁盘上的文件' }).click(); await sleep(400);
  st.dlg2 = await page.getByText('在确认之后又变了').count();
  await page.getByRole('button', { name: '使用磁盘上的文件' }).click(); await sleep(500);
  st.calls = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'reconnect_media').map((t) => ({ token: t.args.confirmToken ?? null, bare: 'confirmReplace' in t.args })));
  st.listAfter = await page.getByText('来源还没核对').count();
  add('V3.confirm_token_bound_to_candidate', st.dlg1 >= 1 && st.dlg2 >= 1 && st.calls.length === 3 && st.calls[0].token === null && st.calls[1].token === 't1' && st.calls[2].token === 't2' && st.calls.every((c) => !c.bare) && st.listAfter === 0,
    '确认换片只回传后端给出的一次性凭据；文件在确认后又变 → 后端给出新差异，再确认一次才登记；不发裸 true', st);
  await page.close();
}

// ---------------- 第七轮 W1：来源不可靠的草稿：提示说明原因，三个选择，恢复后保存禁用、只能另存
async function w1(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => { window.__mock.recovery = { key: 'p1-1-0', error: null, autosave_path: 'x', autosave_ms: 2, file_ms: 1, segments: 3, source_conflict: '磁盘上的工程与这份草稿的来源对不上：原路径上的工程在草稿之后被修改或替换过' }; });
  await openProject(page, [0]);
  const st = { banner: await page.locator('[data-testid="source-conflict"]').innerText().catch(() => ''), btns: await page.locator('[data-testid="source-conflict"] button').allTextContents() };
  await page.evaluate(() => (window.__trace.length = 0));
  await page.getByRole('button', { name: '查看草稿' }).click(); await sleep(300);
  st.calls = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'resolve_recovery').map((t) => t.args.action));
  st.saveDisabled = await page.getByRole('button', { name: '保存', exact: true }).first().isDisabled();
  st.conflict = await page.locator('[data-testid="conflict"]').innerText().catch(() => '');
  await page.keyboard.press('Control+s'); await sleep(300);
  st.saves = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'save_project').length);
  add('W1.source_conflict_prompt_and_save_blocked', /修改或替换过/.test(st.banner) && /没有可靠的来源/.test(st.banner) && st.btns.join('|') === '保留当前版|查看草稿|另存副本' && st.calls[0] === 'restore' && st.saveDisabled && /另存为新工程/.test(st.conflict) && st.saves === 0,
    '提示说明磁盘工程有改动、草稿没有可靠来源，给出保留当前版 / 查看草稿 / 另存副本；查看后保存禁用、Ctrl+S 不发保存，只能另存', st);
  await page.close();
  // 「保留当前版」= 稍后处理（草稿留在列表），不删除草稿
  const p2 = (await newPage(browser, fmt)).page;
  await p2.evaluate(() => { window.__mock.recovery = { key: 'p1-1-0', error: null, autosave_path: 'x', autosave_ms: 2, file_ms: 1, segments: 3, source_conflict: '磁盘上的工程与这份草稿的来源对不上：无法确认草稿基于原路径上的哪一份文件' }; });
  await openProject(p2, [0]);
  await p2.evaluate(() => (window.__trace.length = 0));
  await p2.getByRole('button', { name: '保留当前版' }).click(); await sleep(300);
  const calls = await p2.evaluate(() => window.__trace.filter((t) => t.cmd === 'resolve_recovery').map((t) => t.args.action));
  add('W1.keep_current_keeps_draft', calls.join(',') === 'later', '保留当前版只收起提示（later），不发 discard，草稿仍在待恢复列表', calls);
  await p2.close();
}

// ---------------- 第七轮 W3：登记失败且文件未还原：如实提示、提供重试与另存，重试成功后提示消失
async function w3(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => { window.__mock.saveNotRestored = true; });
  await openProject(page, [0]);
  await page.getByRole('button', { name: '保存', exact: true }).first().click(); await sleep(400);
  const st = { banner: await page.locator('[data-testid="save-issue"]').innerText().catch(() => ''), toast: await page.locator('.toasts').innerText().catch(() => '') };
  st.btns = await page.locator('[data-testid="save-issue"] button').allTextContents();
  await page.getByRole('button', { name: '重试保存' }).click(); await sleep(400);
  st.after = await page.locator('[data-testid="save-issue"]').count();
  add('W3.not_restored_reported_and_retry', /文件未还原/.test(st.banner) && !/已恢复原状/.test(st.banner + st.toast) && st.btns.join('|') === '重试保存|另存为新工程' && st.after === 0,
    '登记失败且文件未还原：显示真实状态，不说「已恢复原状」；提供重试保存与另存；重试成功后提示消失', st);
  await page.close();
}

// ---------------- 第七轮 W5：规格不符的确认也只回传后端给出的凭据；文件再变就再确认
async function w5(browser, fmt) {
  const { page } = await newPage(browser, fmt);
  await page.evaluate(() => {
    window.__mock.nullClipIdx = [1];
    window.__mock.mismatchScript = [{ token: 'm1', msg: '新文件与原素材不一致：分辨率不同' }, { token: 'm2', msg: '刚才的确认已不适用（文件、素材库记录或工程在确认之后有变化）' }];
  });
  await openProject(page, [0, 1]);
  await page.evaluate(() => (window.__trace.length = 0));
  await page.getByRole('button', { name: '确认来源' }).first().click(); await sleep(400);
  const st = { dlg1: await page.getByText('分辨率不同').count() };
  await page.getByRole('button', { name: '仍然使用' }).click(); await sleep(400);
  st.dlg2 = await page.getByText('刚才的确认已不适用').count();
  await page.getByRole('button', { name: '仍然使用' }).click(); await sleep(500);
  st.calls = await page.evaluate(() => window.__trace.filter((t) => t.cmd === 'reconnect_media').map((t) => ({ token: t.args.confirmToken ?? null })));
  st.listAfter = await page.getByText('来源还没核对').count();
  add('W5.mismatch_confirm_uses_token', st.dlg1 >= 1 && st.dlg2 >= 1 && st.calls.length === 3 && st.calls[0].token === null && st.calls[1].token === 'm1' && st.calls[2].token === 'm2' && st.listAfter === 0,
    '规格不符时只回传后端给出的一次性凭据；确认后文件再变 → 再确认一次才登记', st);
  await page.close();
}

// ---------------- 第七轮 A：陈旧查询回包不改变列表、选中项和播放对象；请求时间线 5 个时点 + 后端三段按 request_id 合并
async function a1(browser, fmt) {
  const { page, errors } = await newPage(browser, fmt);
  await cardClick(page, 0); // 选中并播放 A
  await page.waitForFunction(() => (document.querySelector('section[aria-label="预览与截取"] video')?.currentTime ?? 0) > 0.2, null, { timeout: 5000 }).catch(() => {});
  await page.evaluate(() => { window.__mock.searchDelay = { 慢: 900 }; window.__mock.searchOrder = { 慢: ['clipW'], 快: ['clipB', 'clipA'] }; });
  const box = page.locator('input[aria-label="搜索素材"]');
  await box.fill('慢');
  await sleep(60);
  await box.fill('快');
  await sleep(400);
  const mid = { list: await page.locator('.item[role=option] .cap b').allTextContents() };
  await sleep(1100); // 「慢」的回包在这期间到达
  const st = await page.evaluate(() => {
    const opts = [...document.querySelectorAll('.item[role=option]')];
    const sel = opts.filter((o) => o.getAttribute('aria-selected') === 'true').map((o) => o.querySelector('.cap b')?.textContent);
    const v = document.querySelector('section[aria-label="预览与截取"] video');
    const tr = window.__vmSearchTrace;
    return { list: opts.map((o) => o.querySelector('.cap b')?.textContent), sel, src: v?.currentSrc ?? '', marks: tr.marks.map((m) => ({ ...m })), merged: tr.merged() };
  });
  const slow = st.marks.find((m) => m.text === '慢');
  const fast = st.marks.find((m) => m.text === '快');
  const fm = st.merged.find((m) => m.text === '快');
  const mono = fast && [fast.submit, fast.send, fast.recv, fast.list, fast.visible].every((x, i, a) => typeof x === 'number' && (i === 0 || x >= a[i - 1]));
  const sameList = JSON.stringify(mid.list) === JSON.stringify(st.list);
  add('A.stale_search_keeps_selection_and_player', !!slow && slow.outcome === 'stale' && slow.list == null && !!fast && fast.outcome === 'applied' && sameList &&
    st.list.length === 2 && /校准 B|合成 B/.test(st.list[0]) && st.sel.length === 1 && /合成 A/.test(st.sel[0]) && st.src.includes('clipA') && errors.length === 0,
    '「慢」的回包晚于「快」到达：被丢弃（stale），列表仍是「快」的两条，选中项与播放对象仍是 A', { mid: mid.list, list: st.list, sel: st.sel, src: st.src.replace(/\?.*/, ''), slow: slow?.outcome, fast: fast?.outcome, errors });
  add('A.request_timeline_merged_by_id', !!fm && mono && fm.backend_request_id === fast.request_id && fm.backend_ms === 0.075 && typeof fm.ipc_ms === 'number' &&
    st.marks.every((m) => m.request_id && new Set(st.marks.map((x) => x.request_id)).size === st.marks.length),
    '每次查询一个请求号；当前请求有提交≤发请求≤收结果≤列表更新≤首屏可见 5 个时点，后端三段按请求号并入（ipc = 往返 − 后端，时长相减）', { fast, merged: fm });
  fs.writeFileSync(path.join(out, 'a1-search-trace.json'), JSON.stringify({ marks: st.marks, merged: st.merged }, null, 2));
  await page.close();
}

// ---------------- 第七轮 B：工作台贯通矩阵——命令层测试生成的每一步视图交给真实前端渲染，核对按钮与提示条和后端规则一致
async function b1(browser, fmt) {
  const fx = JSON.parse(fs.readFileSync(path.join(__dirname, 'fixtures', 'b-matrix.json'), 'utf8'));
  const rows = [];
  for (const r of fx.rows) {
    const { page, errors } = await newPage(browser, fmt);
    await page.evaluate((v) => { window.__mock.rawView = v; }, r.view);
    await openProject(page, [0]);
    await sleep(250);
    const got = await page.evaluate(() => {
      const sec = document.querySelector('section[aria-label="成片预览"]');
      const tb = [...sec.querySelectorAll('.row.spread button')];
      const en = (f) => { const b = tb.find(f); return b ? !b.disabled : 'missing'; };
      const banners = [...sec.querySelectorAll(':scope > div.err, :scope > div.warn')].map((d) => [...d.querySelectorAll('button')].map((b) => b.innerText.trim())).filter((x) => x.length);
      return {
        save: en((b) => b.innerText.trim() === '保存'), save_as: en((b) => b.innerText.trim() === '另存为'),
        undo: en((b) => (b.getAttribute('aria-label') ?? '').startsWith('撤销')), redo: en((b) => (b.getAttribute('aria-label') ?? '').startsWith('重做')),
        export: en((b) => b.innerText.trim() === '导出'), banners,
        segs: document.querySelectorAll('.seg').length, title: sec.querySelector('h2')?.innerText ?? '',
      };
    });
    const exp = r.expect_ui;
    const same = ['save', 'save_as', 'undo', 'redo', 'export'].every((k) => got[k] === exp[k]) && JSON.stringify(got.banners) === JSON.stringify(exp.banners) && got.segs === r.segments.length && errors.length === 0;
    rows.push({ step: r.step, ok: same, expect: exp, got, errors });
    await page.close();
  }
  fs.writeFileSync(path.join(out, 'b1-workbench-matrix.json'), JSON.stringify(rows, null, 2));
  const bad = rows.filter((x) => !x.ok);
  add('B.workbench_matrix_buttons', rows.length === fx.rows.length && rows.length >= 12 && bad.length === 0,
    `命令层 ${fx.rows.length} 步视图逐一渲染：保存/另存为/撤销/重做/导出的可点状态与提示条按钮都与后端规则一致`, bad.length ? bad : rows.map((x) => x.step));
}

// ---------------- 第七轮 D：最小化/还原后的状态自检（无窗口：用模拟的 visibilitychange 驱动；真机计时见 scripts/minrestore-check.ps1）
async function d1(browser, fmt) {
  const vis = async (page, state) => page.evaluate((st) => {
    if (!window.__visPatched) { Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => window.__vis ?? 'visible' }); window.__visPatched = true; }
    window.__vis = st; document.dispatchEvent(new Event('visibilitychange'));
  }, state);
  {
    const { page, errors } = await newPage(browser, fmt);
    await cardClick(page, 1);
    await page.waitForFunction(() => (document.querySelector('section[aria-label="预览与截取"] video')?.currentTime ?? 0) > 0.2, null, { timeout: 5000 }).catch(() => {});
    await page.evaluate(() => { const v = document.querySelector('section[aria-label="预览与截取"] video'); v.pause(); v.currentTime = 1.0; });
    await sleep(300);
    await page.evaluate(() => (window.__trace.length = 0));
    await vis(page, 'hidden'); await sleep(300); await vis(page, 'visible'); await sleep(400);
    const st = await page.evaluate(() => ({ recs: (window.__vmResume ?? []).map((r) => ({ ...r })), sent: window.__trace.filter((t) => t.cmd === 'report_resume').map((t) => t.args.record) }));
    const r = st.recs[st.recs.length - 1];
    add('D.resume_state_preserved', st.recs.length === 1 && r.diffs.length === 0 && r.before.highlight === 'clipB' && r.before.player && r.before.player.playing === false &&
      Math.abs(r.after.player.t - 1.0) < 0.06 && typeof r.to_interactive_ms === 'number' && r.hidden_ms >= 250 && st.sent.length === 1 && st.sent[0].diffs.length === 0 && errors.length === 0,
      '隐藏 → 再可见：页面、高亮、预览对象、暂停位置、音量一致；记录恢复到可交互耗时并上报 report_resume', { rec: r, sent: st.sent.length, errors });
    await page.close();
  }
  {
    const { page, errors } = await newPage(browser, fmt);
    await openProject(page, [0, 1]);
    await page.locator('.seg').nth(1).click(); await sleep(300);
    await page.getByRole('button', { name: /锁定/ }).first().click().catch(() => {}); await sleep(300); // 产生未保存的修改
    await page.evaluate(() => (window.__trace.length = 0));
    for (let i = 0; i < 5; i++) { await vis(page, 'hidden'); await sleep(40); await vis(page, 'visible'); await sleep(120); }
    await sleep(300);
    const st = await page.evaluate(() => ({ recs: (window.__vmResume ?? []).map((r) => ({ diffs: r.diffs, before: r.before.project, after: r.after.project, page: r.after.page })), sent: window.__trace.filter((t) => t.cmd === 'report_resume').length }));
    add('D.resume_rapid_toggle_workbench_dirty', st.recs.length === 5 && st.sent === 5 && st.recs.every((r) => r.diffs.length === 0 && r.page === 'workbench' && r.before && r.before.dirty === true && r.after.selected === '#1') && errors.length === 0,
      '工作台有未保存修改时快速连续最小化还原 5 次：5 条记录全部无差异（工程、revision、未保存标记、选中片段不变）', { recs: st.recs, sent: st.sent, errors });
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
    for (const [name, fn] of [['r1', r1], ['r2', r2], ['r3', r3], ['r4', r4], ['r5', r5], ['r7', r7], ['s1', s1], ['s2', s2], ['s9', s9], ['t1', t1], ['t3', t3], ['u2', u2], ['u3', u3], ['v1', v1], ['v3', v3], ['w1', w1], ['w3', w3], ['w5', w5], ['a1', a1], ['b1', b1], ['d1', d1]]) {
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
