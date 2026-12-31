// 第七轮 A：陈旧回包不改变选中项、首屏和播放对象；请求时间线按 request_id 合并（只做时长相减）。
import { describe, expect, it } from 'vitest';
import { SearchTracer, applyMore, applyReload, firstScreen, merge, pct, summarize, type LibView } from './searchflow';
import type { ClipSummary, SearchResult } from './types';

const clip = (id: string): ClipSummary =>
  ({ id, file_name: id + '.mp4', path: 'D:/' + id, size: 1, duration_ms: 1000, status: 'ok', time_ms: 1, kills: 3, kills_manual: false, favorite: false, tags: [], agent: '芮娜', map: 'x', media_version: 1 }) as unknown as ClipSummary;
const res = (seq: number, ids: string[], request_id?: string): SearchResult =>
  ({ seq, items: ids.map(clip), total: ids.length, counts: { all: ids.length }, next_offset: null, index_version: 1, hidden_selected: 0, request_id }) as SearchResult;

function base(): LibView {
  const items = ['a', 'b', 'c'].map(clip);
  return { items, total: 3, counts: { all: 3 }, hiddenSel: 0, nextOffset: null, version: 1, highlight: 'b', previewId: 'b', previewClip: items[1], playingId: 'b' };
}

describe('第七轮 A：陈旧回包', () => {
  it('序号过时：整份丢弃，列表、首屏、选中、高亮、播放对象都不变', () => {
    const cur = base();
    const before = JSON.stringify(cur);
    const first = firstScreen(cur.items, 2, 100, 300);
    // 用户先搜 x（seq 1），再搜 y（seq 2）；x 的回包晚到
    expect(applyReload(cur, res(1, ['z1', 'z2']), { seq: 2, requestId: 'r2' })).toBeNull();
    expect(applyMore(cur, res(1, ['z3']), { seq: 2, requestId: 'r2' })).toBeNull();
    expect(JSON.stringify(cur)).toBe(before);
    expect(firstScreen(cur.items, 2, 100, 300)).toEqual(first);
  });
  it('序号相同但请求号不是最后发出的那个（同序号重放）：丢弃', () => {
    const cur = base();
    expect(applyReload(cur, res(2, ['z1'], 'r-old'), { seq: 2, requestId: 'r-new' })).toBeNull();
  });
  it('当前回包：替换列表与首屏；选中、高亮、播放对象保持；预览卡片刷新为新回包同 ID 那条', () => {
    const cur = base();
    const r = res(2, ['b', 'q'], 'r2');
    r.items[0].favorite = true;
    const n = applyReload(cur, r, { seq: 2, requestId: 'r2' })!;
    expect(n.items.map((c) => c.id)).toEqual(['b', 'q']);
    expect(firstScreen(n.items, 1, 100, 300)).toEqual(['b', 'q']);
    expect([n.highlight, n.previewId, n.playingId]).toEqual(['b', 'b', 'b']);
    expect(n.previewClip?.favorite).toBe(true);
  });
  it('当前回包不含正在播放的条目：播放对象与预览卡片都不被替换', () => {
    const cur = base();
    const n = applyReload(cur, res(3, ['x', 'y'], 'r3'), { seq: 3, requestId: 'r3' })!;
    expect(n.playingId).toBe('b');
    expect(n.previewClip).toBe(cur.previewClip);
  });
  it('旧后端不带请求号：只按序号判定（兼容）', () => {
    expect(applyReload(base(), res(5, ['a']), { seq: 5, requestId: 'r5' })).not.toBeNull();
  });
  it('翻页：当前回包追加且不重复', () => {
    const n = applyMore(base(), res(4, ['c', 'd'], 'r4'), { seq: 4, requestId: 'r4' })!;
    expect(n.items.map((c) => c.id)).toEqual(['a', 'b', 'c', 'd']);
    expect(n.highlight).toBe('b');
  });
});

describe('第七轮 A：请求时间线', () => {
  it('5 个时点 + 后端三段按 request_id 合并；往返减后端得到 IPC（时长相减）', () => {
    const t = new SearchTracer();
    t.begin({ request_id: 'r1', seq: 1, text: '三杀 芮娜', sort: 'new', submit: 100 });
    t.get('r1')!.send = 104;
    t.received('r1', { ...res(1, ['a']), request_id: 'r1', timing: { request_id: 'r1', recv_us: 100, search_us: 2400, serialize_us: 500 } }, 110);
    t.settle('r1', 'applied');
    t.mark('r1', 'list', 112);
    t.mark('r1', 'visible', 130);
    const m = merge(t.get('r1')!);
    expect(m).toMatchObject({ submit_to_send_ms: 4, round_trip_ms: 6, recv_to_list_ms: 2, list_to_visible_ms: 18, input_to_visible_ms: 30, backend_ms: 3, ipc_ms: 3, backend_request_id: 'r1' });
  });
  it('过时、出错、未认领的回包分别计数；后端耗时请求号对不上时不采信', () => {
    const t = new SearchTracer();
    for (const id of ['a', 'b', 'c']) t.begin({ request_id: id, seq: 1, text: id, sort: null, submit: 0 });
    t.received('a', { ...res(1, ['x']), timing: { request_id: 'zzz', recv_us: 1, search_us: 1, serialize_us: 1 } }, 5);
    t.settle('a', 'stale');
    t.received('b', null, 6, '失败');
    t.received('nope', res(1, []), 7);
    const s = summarize(t.merged());
    expect([s.count, s.stale, s.error, s.pending, s.applied]).toEqual([3, 1, 1, 1, 0]);
    expect(t.get('a')!.backend).toBeNull();
  });
  it('环形上限：只保留最近 N 条', () => {
    const t = new SearchTracer(3);
    for (let i = 0; i < 5; i++) t.begin({ request_id: 'r' + i, seq: i, text: '', sort: null, submit: i });
    expect(t.marks.map((m) => m.request_id)).toEqual(['r2', 'r3', 'r4']);
    expect(t.get('r0')).toBeUndefined();
  });
  it('分位数与 Rust 侧相同算法（第 ceil(p·n) 个）', () => {
    expect(pct([3, 1, 2, 4], 0.5)).toBe(2);
    expect(pct([3, 1, 2, 4], 0.95)).toBe(4);
    expect(pct([], 0.5)).toBeNull();
  });
});
