import { describe, expect, it } from 'vitest';
import { compare, type ResumeSnapshot } from './resumecheck';

const base = (): ResumeSnapshot => ({
  page: 'library', scroll: 480, highlight: 'b', previewId: 'b',
  player: { playing: false, t: 12.5, volume: 0.8, muted: false },
  project: { id: 'p1', revision: 7, dirty: true, selected: 's2' },
  jobs: { j1: 'running', j2: 'queued' },
});

describe('第七轮 D：最小化还原状态比对', () => {
  it('完全一致：无差异', () => expect(compare(base(), base())).toEqual([]));
  it('播放中进度前进、任务前进：不算差异', () => {
    const a = base(); a.player!.playing = true;
    const b = base(); b.player!.playing = true; b.player!.t = 20; b.jobs = { j1: 'succeeded', j2: 'running' };
    expect(compare(a, b)).toEqual([]);
  });
  it('滚动、选区、声音、暂停位置、草稿、队列的每种变化都被列出', () => {
    const b = base();
    b.scroll = 0; b.highlight = 'a'; b.player = { playing: true, t: 3, volume: 0.2, muted: true };
    b.project = { id: 'p1', revision: 8, dirty: false, selected: null }; b.jobs = { j1: 'queued' };
    const d = compare(base(), b);
    for (const k of ['列表滚动', '高亮', '音量或静音', '暂停位置变化', '自己开始播放', '工程 p1@7', '未保存标记', '选中片段', '任务 j1 running → queued', '任务 j2 消失']) {
      expect(d.some((x) => x.includes(k)), k).toBe(true);
    }
  });
  it('播放进度倒退被列出', () => {
    const a = base(); a.player!.playing = true; a.player!.t = 30;
    const b = base(); b.player!.playing = true; b.player!.t = 2;
    expect(compare(a, b).some((x) => x.includes('倒退'))).toBe(true);
  });
});
