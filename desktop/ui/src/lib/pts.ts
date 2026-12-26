// 时间戳换算：PTS 一律用 BigInt，避免超过 JS 安全整数时失真。界面秒数 = (pts − start_pts) × time_base。
import type { Pts, Rational } from './types';

export const big = (p: Pts): bigint => (typeof p === 'bigint' ? p : BigInt(typeof p === 'number' ? Math.trunc(p) : p));
export const ptsStr = (p: bigint): string => p.toString();

/** 界面秒数（相对素材开头）。 */
export function ptsToSec(p: Pts, tb: Rational, start: Pts = 0): number {
  const d = big(p) - big(start);
  return (Number(d) * tb[0]) / tb[1];
}

/** 秒 → 最近的整数 PTS（四舍五入）。 */
export function secToPts(sec: number, tb: Rational, start: Pts = 0): bigint {
  const v = Math.round((sec * tb[1]) / tb[0]);
  return big(start) + BigInt(v);
}

export const ratToNum = (r: Rational | null | undefined): number => (r ? r[0] / r[1] : 0);

export function fmtTime(sec: number, withMs = false): string {
  if (!isFinite(sec) || sec < 0) sec = 0;
  const m = Math.floor(sec / 60);
  const s = sec - m * 60;
  const ss = withMs ? s.toFixed(2).padStart(5, '0') : String(Math.floor(s)).padStart(2, '0');
  return `${String(m).padStart(2, '0')}:${ss}`;
}

export function fmtBytes(n: number): string {
  if (n >= 1024 ** 3) return (n / 1024 ** 3).toFixed(2) + ' GB';
  if (n >= 1024 ** 2) return (n / 1024 ** 2).toFixed(1) + ' MB';
  return Math.max(0, Math.round(n / 1024)) + ' KB';
}

export function fmtDate(ms: number | null): string {
  if (!ms) return '';
  const d = new Date(ms);
  const p = (x: number) => String(x).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export const killLabel = (k: number) => (['', '', '', '三杀', '四杀', '五杀'][k] || '');
