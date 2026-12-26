// 播放诊断基准：仅在环境变量 VM_BENCH_PLAY 指向校准片目录时运行。
// 计时：点击时刻（performance.now）→ 帧回调报告的送显时间（诊断值，不等于屏幕可见时间）。
// 正确性：把呈现的帧画到画布上读条码，核对片号与首帧帧号，错误画面计失败。
import { invoke } from '@tauri-apps/api/core';
import { api } from './api';
import type { Player } from './player';

const BITS = 24, X0 = 0.1, X1 = 0.9, Y0 = 0.77, Y1 = 0.83;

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

export async function runBench(getPlayer: () => Player | undefined, cfg: { dir: string; rounds: number; clips: number }) {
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
  const player = getPlayer()!;
  player.autoplay = false;
  const cv = document.createElement('canvas');
  const samples: any[] = [];
  // 热身一次
  if (clips[0]) await openOnce(player, clips[0].id, cv);
  for (let round = 0; round < cfg.rounds; round++) {
    for (const c of clips) {
      const expect = c.file_name.replace(/\.mp4$/i, '').slice(-1);
      const s = await openOnce(player, c.id, cv);
      samples.push({ round, clip: c.file_name, expect, ...s, correct: s.code?.id === expect && s.code?.frame === 0 });
    }
  }
  const ok = samples.filter((s) => s.correct && s.ms != null && s.ms < 5000).map((s) => s.ms as number);
  const report = {
    kind: 'PLAY-01 诊断（帧回调计时 + 画布读条码核对）',
    ua: navigator.userAgent,
    planned: cfg.rounds * clips.length,
    measured: samples.length,
    correct: samples.filter((s) => s.correct).length,
    timeouts: samples.filter((s) => s.ms == null || s.ms >= 5000).length,
    p50_ms: ok.length ? pct(ok, 0.5) : null,
    p95_ms: ok.length >= 20 ? pct(ok, 0.95) : null,
    samples,
  };
  await invoke('save_bench', { report });
  await invoke('exit_app');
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
