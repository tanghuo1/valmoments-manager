// 播放会话：请求身份 (clip_id, media_version, session_seq, seek_seq)。
// 切片立即停旧声、清旧画面，过时的回包、帧回调和错误一律丢弃；只有最新会话能更新进度与边界。
// 界面只通过 on() 订阅的快照取状态（Svelte 组件把快照写进 $state），不要直接读类字段。
import { api, ApiError, hint } from './api';
import type { FrameAt, OpenClip } from './types';
import { ptsToSec, secToPts, ptsStr } from './pts';

export type PlayState = 'idle' | 'loading' | 'ready' | 'playing' | 'paused' | 'ended' | 'error';

export interface PlayLogEntry {
  clip_id: string;
  seq: number;
  click_ms: number; // 点击事件时间（performance.now）
  frame_ms: number | null; // 帧回调报告的送显时间（诊断，不等于可见时间）
  media_time: number | null;
  ok: boolean;
  error?: string;
}

declare global {
  interface Window {
    __vmPlayLog?: PlayLogEntry[];
  }
}

/** 播放器快照：每次状态、会话或进度变化都发出完整的一份。 */
export interface PlayerSnapshot {
  state: PlayState;
  info: OpenClip | null;
  time: number;
  error: string | null;
  seq: number;
  seekSeq: number;
  clipId: string | null;
  mediaVersion: number | null;
}

export interface PlayerListener {
  (s: PlayerSnapshot): void;
}

type VFC = (now: number, meta: { mediaTime: number; presentedFrames: number; expectedDisplayTime: number }) => void;
type VideoWithVFC = HTMLVideoElement & { requestVideoFrameCallback?: (cb: VFC) => number; cancelVideoFrameCallback?: (h: number) => void };

export const IDLE: PlayerSnapshot = { state: 'idle', info: null, time: 0, error: null, seq: 0, seekSeq: 0, clipId: null, mediaVersion: null };

export class Player {
  video: HTMLVideoElement;
  seq = 0;
  seekSeq = 0;
  info: OpenClip | null = null;
  state: PlayState = 'idle';
  error: string | null = null;
  autoplay = true;
  private listeners = new Set<PlayerListener>();
  private expectUrl = '';
  /** 播放到该源时间（秒，排他）即暂停；用于时间线片段出点、接缝短预览 */
  private endAt: number | null = null;
  private onReachEnd: (() => void) | null = null;
  private vfcHandle = 0;

  constructor(video: HTMLVideoElement) {
    this.video = video;
    window.__vmPlayLog ??= [];
    const own = () => !!this.expectUrl && this.video.currentSrc === this.expectUrl;
    video.addEventListener('playing', () => {
      if (!own()) return;
      this.set('playing');
      this.watchEnd();
    });
    video.addEventListener('pause', () => own() && (this.state === 'playing' || this.state === 'loading') && this.set('paused'));
    video.addEventListener('timeupdate', () => {
      if (!own()) return;
      if (this.loopRange && this.video.currentTime >= this.loopRange[1]) this.video.currentTime = this.loopRange[0];
      this.checkEnd();
      this.emit();
    });
    video.addEventListener('ended', () => {
      if (!own()) return;
      if (this.loopRange) {
        this.video.currentTime = this.loopRange[0];
        void this.video.play();
        return;
      }
      this.set('ended');
      void api.setPlaying(false).catch(() => {});
      if (this.onReachEnd) {
        const f = this.onReachEnd;
        this.clearEnd();
        f();
      } else this.onEnded?.();
    });
    video.addEventListener('seeked', () => own() && this.emit());
    video.addEventListener('error', () => {
      if (!own()) return; // 过时的错误不覆盖当前状态
      this.error = '无法播放这个视频（可能是编码不受支持或文件正在写入）';
      this.info = null; // 失败的会话不保留可编辑的媒体信息，相关按钮随之禁用
      this.set('error');
    });
  }

  on(l: PlayerListener) {
    this.listeners.add(l);
    l(this.snapshot());
    return () => this.listeners.delete(l);
  }
  snapshot(): PlayerSnapshot {
    return {
      state: this.state,
      info: this.info,
      time: this.time,
      error: this.error,
      seq: this.seq,
      seekSeq: this.seekSeq,
      clipId: this.info?.clip_id ?? null,
      mediaVersion: this.info?.media_version ?? null,
    };
  }
  private emit() {
    const s = this.snapshot();
    for (const l of this.listeners) l(s);
  }
  private set(s: PlayState) {
    this.state = s;
    this.emit();
  }

  get time(): number {
    return this.video.currentTime || 0;
  }

  /** 当前显示帧对应的源 PTS（字符串，BigInt 精度）。 */
  currentPts(): string {
    if (!this.info) return '0';
    const v = this.info.probe.video;
    return ptsStr(secToPts(this.time, v.time_base, v.start_pts));
  }

  /** 清空画面与声音（切片、离开页面、关闭时），并释放解码会话。 */
  clear() {
    this.expectUrl = '';
    this.clearEnd();
    try {
      this.video.pause();
    } catch {}
    this.video.removeAttribute('src');
    this.video.load();
    void api.setPlaying(false).catch(() => {});
  }

  /** 让当前会话失效并回到空闲（页面隐藏时用）。迟到的回包会因 seq 变化被丢弃。 */
  suspend() {
    this.seq++;
    this.clear();
    this.info = null;
    this.error = null;
    this.set('idle');
  }

  private clearEnd() {
    this.endAt = null;
    this.onReachEnd = null;
    const v = this.video as VideoWithVFC;
    if (this.vfcHandle && v.cancelVideoFrameCallback) v.cancelVideoFrameCallback(this.vfcHandle);
    this.vfcHandle = 0;
  }

  /** 设定排他终点（源秒数）。到达时暂停在最后一帧并回调。 */
  setEnd(endSec: number | null, onReach: (() => void) | null) {
    this.clearEnd();
    this.endAt = endSec;
    this.onReachEnd = onReach;
    if (!this.video.paused) this.watchEnd();
  }

  private frameDur(): number {
    const v = this.info?.probe.video;
    const f = v?.avg_fps && v.avg_fps[0] > 0 ? v.avg_fps : v?.r_fps;
    return f && f[0] > 0 ? f[1] / f[0] : 1 / 60;
  }

  private checkEnd(mediaTime?: number) {
    if (this.endAt == null || !this.info) return false;
    const t = mediaTime ?? this.video.currentTime;
    // 下一帧会越过出点：在当前帧停下（出点排他）
    if (t + this.frameDur() * 0.5 >= this.endAt) {
      const f = this.onReachEnd;
      const end = this.endAt;
      this.clearEnd();
      this.video.pause();
      const last = Math.max(0, end - this.frameDur() * 0.5);
      if (Math.abs(this.video.currentTime - last) > this.frameDur()) this.video.currentTime = last;
      void api.setPlaying(false).catch(() => {});
      this.set('ended');
      // 离开帧回调再接下一段：在 requestVideoFrameCallback 回调里直接换 src 会让部分 Chromium 版本的渲染进程崩溃
      if (f) setTimeout(f, 0);
      return true;
    }
    return false;
  }

  /** 逐帧检查终点（requestVideoFrameCallback），比 timeupdate 的 ~250 ms 精度高；不支持时退回 timeupdate。 */
  private watchEnd() {
    const v = this.video as VideoWithVFC;
    if (this.endAt == null || !v.requestVideoFrameCallback || this.vfcHandle) return;
    const seq = this.seq;
    const tick: VFC = (_now, meta) => {
      this.vfcHandle = 0;
      if (seq !== this.seq || this.endAt == null) return;
      if (this.checkEnd(meta.mediaTime)) return;
      if (!this.video.paused) this.vfcHandle = v.requestVideoFrameCallback!(tick);
    };
    this.vfcHandle = v.requestVideoFrameCallback(tick);
  }

  async open(clipId: string, opts: { play?: boolean; at?: number; clickMs?: number; useProxy?: boolean } = {}): Promise<boolean> {
    const seq = ++this.seq;
    const click = opts.clickMs ?? performance.now();
    this.clear();
    this.info = null;
    this.error = null;
    this.set('loading');
    const log: PlayLogEntry = { clip_id: clipId, seq, click_ms: click, frame_ms: null, media_time: null, ok: false };
    let r: OpenClip;
    try {
      r = await api.openClip(clipId, seq, opts.useProxy ?? false);
    } catch (e) {
      if (seq !== this.seq) return false;
      this.error = hint(e);
      log.error = e instanceof ApiError ? e.code : String(e);
      window.__vmPlayLog!.push(log);
      this.set('error');
      return false;
    }
    if (seq !== this.seq) return false; // 迟到的回包
    this.info = r;
    this.expectUrl = r.url;
    this.video.src = r.url;
    if (opts.at && opts.at > 0) this.video.currentTime = opts.at;
    this.emit(); // 媒体信息到位即通知界面（时长、按钮），不等首帧
    const anyV = this.video as VideoWithVFC;
    if (anyV.requestVideoFrameCallback) {
      anyV.requestVideoFrameCallback((now, meta) => {
        if (seq !== this.seq || this.video.currentSrc !== r.url) return;
        log.frame_ms = meta.expectedDisplayTime || now;
        log.media_time = meta.mediaTime;
        log.ok = true;
        window.__vmPlayLog!.push(log);
        if (this.state === 'loading') this.set(this.video.paused ? 'ready' : 'playing');
      });
    }
    this.video.addEventListener(
      'loadeddata',
      () => {
        if (seq === this.seq && this.state === 'loading') this.set('ready');
      },
      { once: true },
    );
    if (opts.play ?? this.autoplay) {
      void api.setPlaying(true).catch(() => {});
      this.video.play().catch(() => {
        if (seq === this.seq && this.state === 'loading') this.set('ready');
      });
    }
    return true;
  }

  /** 区间循环与连播：在 timeupdate 中检查 */
  loopRange: [number, number] | null = null;
  onEnded: (() => void) | null = null;

  setVolume(v: number) {
    this.video.volume = Math.max(0, Math.min(1, v));
  }
  setRate(r: number) {
    this.video.playbackRate = r; // 播放倍速只影响预览，不写入导出
  }
  fullscreen() {
    const el = this.video.parentElement ?? this.video;
    if (document.fullscreenElement) void document.exitFullscreen();
    else void el.requestFullscreen?.();
  }

  play() {
    if (!this.info) return;
    void api.setPlaying(true).catch(() => {});
    void this.video.play().catch(() => {});
  }
  pause() {
    this.video.pause();
    void api.setPlaying(false).catch(() => {});
  }
  togglePlay() {
    if (!this.info) return;
    if (this.video.paused) this.play();
    else this.pause();
  }

  seek(sec: number) {
    if (!this.info) return;
    this.seekSeq++;
    const d = this.duration;
    this.video.currentTime = Math.max(0, Math.min(d > 0 ? d : sec, sec));
    this.emit();
  }

  get duration(): number {
    if (!this.info) return 0;
    const v = this.info.probe.video;
    return ptsToSec(v.duration_pts, v.time_base, 0);
  }

  /** 逐帧：后端读真实帧 PTS 表（VFR 也准），停在目标帧起点稍后。 */
  async step(dir: 'next' | 'prev'): Promise<FrameAt | null> {
    if (!this.info) return null;
    const seq = this.seq;
    const my = ++this.seekSeq;
    this.video.pause();
    const fr = await api.resolveFrame(this.info.clip_id, this.currentPts(), dir).catch(() => null);
    if (!fr || seq !== this.seq || my !== this.seekSeq) return null;
    this.video.currentTime = fr.start_sec + 0.0005;
    this.emit();
    return fr;
  }

  /**
   * I 点 = 当前帧起点；O 点 = 当前帧的下一显示边界（排他）。
   * 返回结果附带发起时的会话身份；会话或定位在等待期间变化则返回 null（旧结果丢弃）。
   */
  async markAt(): Promise<(FrameAt & { clip_id: string; media_version: number; seq: number }) | null> {
    if (!this.info) return null;
    const seq = this.seq;
    const seek = this.seekSeq;
    const info = this.info;
    const fr = await api.resolveFrame(info.clip_id, this.currentPts(), 'at').catch(() => null);
    if (!fr || seq !== this.seq || seek !== this.seekSeq || this.info !== info) return null;
    return { ...fr, clip_id: info.clip_id, media_version: info.media_version, seq };
  }
}
