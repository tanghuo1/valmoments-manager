import { describe, expect, it } from 'vitest';
import { big, ptsToSec, secToPts, fmtTime } from './pts';
import type { ProjectV1 } from './types';
import sample from '../../../tests/fixtures/valmoments/three-clips.vmproj.json';

describe('时间换算', () => {
  it('非零起点与大时间戳', () => {
    expect(ptsToSec(720000, [1, 90000], 0)).toBe(8);
    expect(ptsToSec(1500, [1, 1000], 500)).toBe(1);
    expect(secToPts(8, [1, 90000], 0)).toBe(720000n);
    expect(big('90071992547409990') + 1n).toBe(90071992547409991n);
    expect(fmtTime(65.5, true)).toBe('01:05.50');
  });
  it('工程样例符合前端类型（往返）', () => {
    const p = sample as unknown as ProjectV1;
    expect(p.version).toBe(1);
    expect(p.timeline.map((s) => s.id)).toEqual(['seg-1', 'seg-2', 'seg-3']);
    const back = JSON.parse(JSON.stringify(p)) as ProjectV1;
    expect(back).toEqual(p);
    const total = p.timeline.reduce((t, s) => {
      const m = p.media.find((x) => x.id === s.media_id)!;
      return t + ptsToSec(big(s.out_pts) - big(s.in_pts), m.time_base, 0);
    }, 0);
    expect(total).toBe(30);
  });
});
