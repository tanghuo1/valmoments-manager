// 播放诊断基准：仅在环境变量 VM_BENCH_PLAY 指向校准片目录时运行。
// 计时：点击时刻（performance.now）→ 帧回调报告的送显时间（诊断值，不等于屏幕可见时间）。
// 正确性：把呈现的帧画到画布上读条码，核对片号与首帧帧号，错误画面计失败。
import { invoke } from '@tauri-apps/api/core';
import { api, uid } from './api';
import type { Player } from './player';

const BITS = 24, X0 = 0.1, X1 = 0.9, Y0 = 0.77, Y1 = 0.83;
export const BENCH_PROTOCOL = 'vm-bench-protocol/2';

export function readCode(img: ImageData): { id: string; frame: number } | null {
  const { width: w, height: h, data } = img;
  const y = Math.floor(((Y0 + Y1) / 2) * h);
  const bw = ((X1 - X0) * w) / BITS;
  let word = 0;
  for (let b = 0; b < BITS; b++) {
    const x = Math.floor(X0 * w + (b + 0.5) * bw);
    let s = 0;
    for (let dy = -1; dy <= 1; dy++) for (let dx = -1; dx <= 1; dx++) {
      const i = ((y + dy) * w + (x + dx)) * 4;
      s += 0.299 * data[i] + 0.587 * data[i + 1] + 0.114 * data[i + 2];
    }
    if (s / 9 > 128) word |= 1 << b;
  }
  if (((word >> 20) & 0xf) !== 0b1010) return null;
  const id = String.fromCharCode(96 + ((word >> 16) & 0xf));
  return { id, frame: word & 0xffff };
}

function pct(a: number[], p: number) {
  const s = [...a].sort((x, y) => x - y);
  return s[Math.max(0, Math.ceil(p * s.length) - 1)];
}

export async function runBench(getPlayer: () => Player | undefined, cfg: { dir: string; rounds: number; clips: number; perf02?: boolean }) {
  const sources = await api.listSources();
  if (!sources.some((s) => s.root === cfg.dir)) await api.addSource(cfg.dir);
  let clips: { id: string; file_name: string }[] = [];
  for (let i = 0; i < 240; i++) {
    const r = await api.search({ seq: i, text: '', tz_offset_min: 0, offset: 0, limit: 100, index_version: 0, sort: 'old' }, []);
    clips = r.items.filter((c) => c.duration_ms).map((c) => ({ id: c.id, file_name: c.file_name }));
    if (clips.length >= cfg.clips) break;
    await new Promise((r) => setTimeout(r, 1000));
  }
  clips.sort((a, b) => a.file_name.localeCompare(b.file_name));
  // 分母固定为配置值（10 段 × 5 轮），不随实际找到的片数缩小；缺片在分析时判失败
  const use = clips.slice(0, cfg.clips);
  const player = getPlayer()!;
  player.autoplay = false;
  const cv = document.createElement('canvas');
  const samples: any[] = [];
  // 热身一次
  if (use[0]) await openOnce(player, use[0].id, cv);
  for (let round = 0; round < cfg.rounds; round++) {
    for (const c of use) {
      const expect = c.file_name.replace(/\.mp4$/i, '').slice(-1);
      const s = await openOnce(player, c.id, cv);
      samples.push({ round, clip: c.file_name, clip_id: c.id, expect, ...s, correct: s.code?.id === expect && s.code?.frame === 0 });
    }
  }
  const ok = samples.filter((s) => s.correct && s.ms != null && s.ms < 5000).map((s) => s.ms as number);
  const report = {
    // 合法场景清单的协议版本（docs/rewrite/tools/bench-scenario.json；vmtest 单元测试核对两处一致）
    protocol: BENCH_PROTOCOL,
    kind: 'PLAY-01 诊断（帧回调计时 + 画布读条码核对）',
    ua: navigator.userAgent,
    config: { rounds: cfg.rounds, clips: cfg.clips },
    found_clips: clips.length,
    planned: cfg.rounds * cfg.clips,
    measured: samples.length,
    correct: samples.filter((s) => s.correct).length,
    timeouts: samples.filter((s) => s.ms == null || s.ms >= 5000).length,
    p50_ms: ok.length ? pct(ok, 0.5) : null,
    p95_ms: ok.length >= 20 ? pct(ok, 0.95) : null,
    samples,
  };
  if (cfg.perf02 && use.length) (report as any).perf02 = await perf02(player, use, cv);
  await invoke('save_bench', { report });
  await invoke('exit_app');
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** PERF-02：基线（静置 60 秒后再 60 秒）→ 三轮（100 次同序切片 + 5 次编码开始后取消 → 静置 60 秒后再 60 秒）。
 *  每次切片记录预期与实际片号；每次取消记录任务 ID、编码是否已开始、取消终态。
 *  进程组内存与 CPU 由外部采样器按时间戳采集，这里只记录各阶段时刻。 */
async function perf02(player: Player, clips: { id: string; file_name: string }[], cv: HTMLCanvasElement) {
  const marks: { name: string; t: number }[] = [];
  const mark = (name: string) => marks.push({ name, t: Date.now() });
  const errors: string[] = [];
  const switches: any[] = [];
  const cancels: any[] = [];
  player.suspend();
  await sleep(60_000);
  mark('baseline_start');
  await sleep(60_000);
  mark('baseline_end');
  for (let round = 1; round <= 3; round++) {
    mark(`round${round}_start`);
    for (let i = 0; i < 100; i++) {
      const c = clips[i % clips.length];
      const expect = c.file_name.replace(/\.mp4$/i, '').slice(-1);
      const r = await openOnce(player, c.id, cv);
      const got = r.code?.id ?? null;
      // 协议 2（W6）：另记读到的帧号，台账与 vmtest 对照场景清单要求的首帧（第 0 帧），缺帧号按错算
      switches.push({ round, i, clip_id: c.id, expect, got, frame: r.code?.frame ?? null, opened: player.info?.clip_id ?? null, ms: r.ms, ok: got === expect && player.info?.clip_id === c.id });
    }
    for (let k = 0; k < 5; k++) {
      const rec: any = { round, k, job_id: null, started: false, progress_at_cancel: null, terminal: null, error: null };
      try {
        const c = clips[k % clips.length];
        const pv = await api.planExport({ clip_id: c.id, fit: 'stretch', aspect: 'wide16x9', height: 720, fps: 60 });
        const id = await api.queueExport({ plan_id: pv.plan_id, request_id: uid(), out_dir: pv.out_dir, name: `取消测试 ${round}-${k}` });
        rec.job_id = id;
        for (let w = 0; w < 400; w++) {
          const j = (await api.listJobs()).find((x) => x.id === id);
          if (j && j.state === 'running' && j.progress > 0) { rec.started = true; rec.progress_at_cancel = j.progress; break; }
          if (j && ['failed', 'succeeded', 'cancelled'].includes(j.state)) { rec.error = `编码开始前已结束：${j.state}`; break; }
          await sleep(50);
        }
        await api.cancelJob(id).catch((e) => (rec.error = String(e)));
        for (let w = 0; w < 400; w++) {
          const j = (await api.listJobs()).find((x) => x.id === id);
          if (j && ['cancelled', 'failed', 'succeeded', 'interrupted'].includes(j.state)) { rec.terminal = j.state; break; }
          await sleep(50);
        }
        if (!rec.terminal) rec.error ??= '20 秒内没有终态';
      } catch (e) {
        rec.error = String(e);
      }
      if (rec.error) errors.push(`取消 ${round}-${k}：${rec.error}`);
      cancels.push(rec);
    }
    player.suspend();
    mark(`round${round}_end`);
    await sleep(60_000);
    mark(`round${round}_recovery_start`);
    await sleep(60_000);
    mark(`round${round}_recovery_end`);
  }
  return { marks, errors, switches, cancels };
}
async function openOnce(player: Player, clipId: string, cv: HTMLCanvasElement) {
  const t0 = performance.now();
  const startLen = window.__vmPlayLog?.length ?? 0;
  await player.open(clipId, { play: false, clickMs: t0 });
  const seq = player.seq;
  let entry: any = null;
  for (let i = 0; i < 250; i++) {
    entry = window.__vmPlayLog?.slice(startLen).find((e) => e.seq === seq && e.ok);
    if (entry) break;
    await new Promise((r) => setTimeout(r, 20));
  }
  const ms = entry?.frame_ms != null ? entry.frame_ms - t0 : null;
  let code = null;
  const v = player.video;
  if (entry && v.videoWidth) {
    cv.width = v.videoWidth;
    cv.height = v.videoHeight;
    const ctx = cv.getContext('2d', { willReadFrequently: true })!;
    ctx.drawImage(v, 0, 0);
    code = readCode(ctx.getImageData(0, 0, cv.width, cv.height));
  }
  await new Promise((r) => setTimeout(r, 150));
  return { ms: ms == null ? null : Math.round(ms * 10) / 10, media_time: entry?.media_time ?? null, code };
}
