// 播放会话：请求身份 (clip_id, media_version, session_seq, seek_seq)。
// 切片立即停旧声、清旧画面，过时的回包、帧回调和错误一律丢弃；只有最新会话能更新进度与边界。
import { api, ApiError, hint } from './api';
import type { FrameAt, OpenClip } from './types';
import { ptsToSec, secToPts, ptsStr } from './pts';

export type PlayState = 'idle' | 'loading' | 'ready' | 'playing' | 'paused' | 'error';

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

export interface PlayerListener {
  (s: { state: PlayState; info: OpenClip | null; time: number; error: string | null; seq: number }): void;
}

type VFC = (now: number, meta: { mediaTime: number; presentedFrames: number; expectedDisplayTime: number }) => void;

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

  constructor(video: HTMLVideoElement) {
    this.video = video;
    window.__vmPlayLog ??= [];
    const own = () => this.expectUrl && this.video.currentSrc === this.expectUrl;
    video.addEventListener('playing', () => own() && this.set('playing'));
    video.addEventListener('pause', () => own() && this.state === 'playing' && this.set('paused'));
    video.addEventListener('timeupdate', () => {
      if (!own()) return;
      if (this.loopRange && this.video.currentTime >= this.loopRange[1]) this.video.currentTime = this.loopRange[0];
      this.emit();
    });
    video.addEventListener('ended', () => {
      if (!own()) return;
      if (this.loopRange) { this.video.currentTime = this.loopRange[0]; void this.video.play(); return; }
      this.onEnded?.();
    });
    video.addEventListener('seeked', () => own() && this.emit());
    video.addEventListener('error', () => {
      if (!own()) return; // 过时的错误不覆盖当前状态
      this.error = '无法播放这个视频（可能是编码不受支持或文件正在写入）';
      this.set('error');
    });
  }

  on(l: PlayerListener) {
    this.listeners.add(l);
    return () => this.listeners.delete(l);
  }
  private emit() {
    for (const l of this.listeners) l({ state: this.state, info: this.info, time: this.time, error: this.error, seq: this.seq });
  }
  private set(s: PlayState) {
    this.state = s;
    this.emit();
  }

  get time(): number {
    return this.video.currentTime || 0;
  }

  /** 当前显示帧对应的源 PTS（字符串）。 */
  currentPts(): string {
    if (!this.info) return '0';
    const v = this.info.probe.video;
    return ptsStr(secToPts(this.time, v.time_base, v.start_pts));
  }

  /** 清空画面与声音（切片、关闭时）。 */
  clear() {
    this.expectUrl = '';
    try {
      this.video.pause();
    } catch {}
    this.video.removeAttribute('src');
    this.video.load();
    void api.setPlaying(false).catch(() => {});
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
    const anyV = this.video as HTMLVideoElement & { requestVideoFrameCallback?: (cb: VFC) => number };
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

  togglePlay() {
    if (!this.info) return;
    if (this.video.paused) {
      void api.setPlaying(true).catch(() => {});
      void this.video.play().catch(() => {});
    } else {
      this.video.pause();
      void api.setPlaying(false).catch(() => {});
    }
  }

  seek(sec: number) {
    if (!this.info) return;
    this.seekSeq++;
    const d = this.duration;
    this.video.currentTime = Math.max(0, Math.min(d > 0 ? d : sec, sec));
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
    return fr;
  }

  /** I 点 = 当前帧起点；O 点 = 当前帧的下一显示边界（排他）。 */
  async markAt(): Promise<FrameAt | null> {
    if (!this.info) return null;
    const seq = this.seq;
    const fr = await api.resolveFrame(this.info.clip_id, this.currentPts(), 'at').catch(() => null);
    return seq === this.seq ? fr : null;
  }
}
