// 第七轮 D：最小化/还原后的状态自检（不改任何状态，只记录）。
// 隐藏时取一份快照：页面、列表滚动、高亮与预览对象、播放器（是否播放、位置、音量、静音）、工程（ID、revision、未保存、选中片段）、任务队列；
// 再次可见后等两帧（界面可交互）取第二份，逐项比对，记录差异与「恢复到可交互」耗时，交给后端（VM_MEMTRIM_LOG 时写入日志）。
// scripts/minrestore-check.ps1 在 Windows 真机按 1/5/15/30/60 秒与长时最小化读取这些记录；无窗口 e2e 用模拟的 visibilitychange 覆盖逻辑。

export interface ResumeSnapshot {
  page: string;
  scroll: number | null;
  highlight: string | null;
  previewId: string | null;
  player: { playing: boolean; t: number; volume: number; muted: boolean } | null;
  project: { id: string; revision: number; dirty: boolean; selected: string | null } | null;
  jobs: Record<string, string>;
}

export interface ResumeRecord {
  hidden_ms: number;
  to_interactive_ms: number;
  diffs: string[];
  before: ResumeSnapshot;
  after: ResumeSnapshot;
  at: number;
}

/** 逐项比对。播放中的进度只要求不倒退（还原期间可能继续播放）；暂停时位置必须不变（±0.05 s）。 */
export function compare(a: ResumeSnapshot, b: ResumeSnapshot): string[] {
  const d: string[] = [];
  if (a.page !== b.page) d.push(`页面 ${a.page} → ${b.page}`);
  if (a.scroll != null && b.scroll != null && Math.abs(a.scroll - b.scroll) > 1) d.push(`列表滚动 ${a.scroll} → ${b.scroll}`);
  if (a.highlight !== b.highlight) d.push(`高亮 ${a.highlight} → ${b.highlight}`);
  if (a.previewId !== b.previewId) d.push(`预览对象 ${a.previewId} → ${b.previewId}`);
  if (!!a.player !== !!b.player) d.push('播放器出现/消失');
  if (a.player && b.player) {
    if (a.player.volume !== b.player.volume || a.player.muted !== b.player.muted) d.push('音量或静音变化');
    if (a.player.playing && b.player.t + 0.05 < a.player.t) d.push(`播放进度倒退 ${a.player.t.toFixed(2)} → ${b.player.t.toFixed(2)}`);
    if (!a.player.playing && Math.abs(b.player.t - a.player.t) > 0.05) d.push(`暂停位置变化 ${a.player.t.toFixed(2)} → ${b.player.t.toFixed(2)}`);
    if (!a.player.playing && b.player.playing) d.push('暂停的播放器自己开始播放');
  }
  if (!!a.project !== !!b.project) d.push('工程打开状态变化');
  if (a.project && b.project) {
    if (a.project.id !== b.project.id || a.project.revision !== b.project.revision) d.push(`工程 ${a.project.id}@${a.project.revision} → ${b.project.id}@${b.project.revision}`);
    if (a.project.dirty !== b.project.dirty) d.push('未保存标记变化');
    if (a.project.selected !== b.project.selected) d.push(`选中片段 ${a.project.selected} → ${b.project.selected}`);
  }
  for (const [id, s] of Object.entries(a.jobs)) {
    const n = b.jobs[id];
    if (n == null) d.push(`任务 ${id} 消失`);
    // 任务只能前进（排队→运行→完成），不能回退或凭空变成失败以外的状态
    else if (order(n) < order(s)) d.push(`任务 ${id} ${s} → ${n}`);
  }
  return d;
}
const ORDER = ['queued', 'running', 'validating', 'committing', 'cancelling', 'succeeded', 'cancelled', 'failed', 'interrupted'];
const order = (s: string) => Math.max(0, ORDER.indexOf(s));

/** 安装监听。collect 读取当前状态；report 交给后端。返回卸载函数。 */
export function installResumeCheck(collect: () => ResumeSnapshot, report: (r: ResumeRecord) => void, doc: Document = document): () => void {
  let before: ResumeSnapshot | null = null;
  let hiddenAt = 0;
  const log: ResumeRecord[] = ((globalThis as any).__vmResume ??= []);
  const on = () => {
    if (doc.visibilityState === 'hidden') {
      before = collect();
      hiddenAt = performance.now();
      return;
    }
    if (!before) return;
    const a = before;
    before = null;
    const shownAt = performance.now();
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        const after = collect();
        const rec: ResumeRecord = { hidden_ms: Math.round(shownAt - hiddenAt), to_interactive_ms: Math.round((performance.now() - shownAt) * 10) / 10, diffs: compare(a, after), before: a, after, at: Date.now() };
        log.push(rec);
        if (log.length > 50) log.shift();
        try { report(rec); } catch { /* 上报失败不影响界面 */ }
      }),
    );
  };
  doc.addEventListener('visibilitychange', on);
  return () => doc.removeEventListener('visibilitychange', on);
}
