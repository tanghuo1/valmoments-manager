// 第七轮 A：素材查找的请求时间线与回包应用规则。
// - 每次查询分配 request_id；前端记录 5 个时点（提交、发请求、收结果、列表更新、首屏可见），全部取自本页 performance.now()；
//   后端三段耗时（接收、检索、序列化）由回包 timing 带回。两边只按 request_id 合并时长，不把不同进程的时刻相减。
// - 回包应用规则是纯函数：过时回包（不是最后一次发出的查询）一律丢弃，不改列表、首屏、选中项和播放对象。
import type { ClipSummary, SearchResult, SearchTiming } from './types';

export type Outcome = 'pending' | 'applied' | 'stale' | 'error';

export interface SearchMarks {
  request_id: string;
  seq: number;
  text: string;
  sort: string | null;
  /** 时点（ms，performance.now） */
  submit: number;
  send?: number;
  recv?: number;
  list?: number;
  visible?: number;
  outcome: Outcome;
  items?: number;
  total?: number;
  backend?: SearchTiming | null;
  error?: string;
}

/** 由 5 个时点算出的界面侧时长，加上后端三段（各自进程内的时长）。ipc_ms = 往返时长 − 后端三段之和（时长相减）。 */
export interface MergedRecord {
  request_id: string;
  seq: number;
  text: string;
  sort: string | null;
  outcome: Outcome;
  items?: number;
  total?: number;
  submit_to_send_ms?: number;
  round_trip_ms?: number;
  recv_to_list_ms?: number;
  list_to_visible_ms?: number;
  input_to_visible_ms?: number;
  backend_recv_ms?: number;
  backend_search_ms?: number;
  backend_serialize_ms?: number;
  backend_ms?: number;
  ipc_ms?: number;
  backend_request_id?: string | null;
}

let counter = 0;
export function newRequestId(seq: number): string {
  counter += 1;
  return `q${Date.now().toString(36)}-${counter.toString(36)}-${seq}`;
}

const r3 = (x: number) => Math.round(x * 1000) / 1000;

export function merge(m: SearchMarks): MergedRecord {
  const out: MergedRecord = { request_id: m.request_id, seq: m.seq, text: m.text, sort: m.sort, outcome: m.outcome, items: m.items, total: m.total };
  if (m.send != null) out.submit_to_send_ms = r3(m.send - m.submit);
  if (m.send != null && m.recv != null) out.round_trip_ms = r3(m.recv - m.send);
  if (m.recv != null && m.list != null) out.recv_to_list_ms = r3(m.list - m.recv);
  if (m.list != null && m.visible != null) out.list_to_visible_ms = r3(m.visible - m.list);
  if (m.visible != null) out.input_to_visible_ms = r3(m.visible - m.submit);
  const b = m.backend;
  if (b) {
    out.backend_request_id = b.request_id ?? null;
    out.backend_recv_ms = b.recv_us / 1000;
    out.backend_search_ms = b.search_us / 1000;
    out.backend_serialize_ms = b.serialize_us / 1000;
    out.backend_ms = (b.recv_us + b.search_us + b.serialize_us) / 1000;
    if (out.round_trip_ms != null) out.ipc_ms = r3(out.round_trip_ms - out.backend_ms);
  }
  return out;
}

export function pct(values: number[], p: number): number | null {
  const s = values.filter((x) => Number.isFinite(x)).sort((a, b) => a - b);
  if (!s.length) return null;
  return s[Math.max(0, Math.ceil(p * s.length) - 1)];
}

export function summarize(recs: MergedRecord[]) {
  const applied = recs.filter((r) => r.outcome === 'applied');
  const keys = ['submit_to_send_ms', 'round_trip_ms', 'recv_to_list_ms', 'list_to_visible_ms', 'input_to_visible_ms', 'backend_recv_ms', 'backend_search_ms', 'backend_serialize_ms', 'backend_ms', 'ipc_ms'] as const;
  const stat: Record<string, { p50: number | null; p95: number | null; n: number }> = {};
  for (const k of keys) {
    const v = applied.map((r) => r[k]).filter((x): x is number => typeof x === 'number');
    stat[k] = { p50: pct(v, 0.5), p95: pct(v, 0.95), n: v.length };
  }
  return {
    count: recs.length,
    applied: applied.length,
    stale: recs.filter((r) => r.outcome === 'stale').length,
    error: recs.filter((r) => r.outcome === 'error').length,
    pending: recs.filter((r) => r.outcome === 'pending').length,
    stat,
  };
}

/** 请求时间线（环形，最多 500 条），同时挂到 window.__vmSearchTrace 供测试与基准读取。 */
export class SearchTracer {
  marks: SearchMarks[] = [];
  private byId = new Map<string, SearchMarks>();
  constructor(private cap = 500) {}
  begin(m: Omit<SearchMarks, 'outcome'>): SearchMarks {
    const rec: SearchMarks = { ...m, outcome: 'pending' };
    this.marks.push(rec);
    this.byId.set(rec.request_id, rec);
    while (this.marks.length > this.cap) {
      const old = this.marks.shift()!;
      this.byId.delete(old.request_id);
    }
    return rec;
  }
  get(id: string) {
    return this.byId.get(id);
  }
  /** 收到回包：只按 request_id 认领（回包带回的请求号），对不上的不记 */
  received(id: string, r: (SearchResult & { timing?: SearchTiming }) | null, at: number, err?: string) {
    const m = this.byId.get(id);
    if (!m) return;
    m.recv = at;
    if (r) {
      m.items = r.items.length;
      m.total = r.total;
      m.backend = r.timing && (r.timing.request_id == null || r.timing.request_id === id) ? r.timing : null;
    } else {
      m.outcome = 'error';
      m.error = err;
    }
  }
  settle(id: string, outcome: Outcome) {
    const m = this.byId.get(id);
    if (m && m.outcome === 'pending') m.outcome = outcome;
  }
  mark(id: string, k: 'list' | 'visible', at: number) {
    const m = this.byId.get(id);
    if (m) m[k] = at;
  }
  merged(): MergedRecord[] {
    return this.marks.map(merge);
  }
}

/** 素材页的列表与选择状态（只列与回包应用有关的部分）。 */
export interface LibView {
  items: ClipSummary[];
  total: number;
  counts: Record<string, number>;
  hiddenSel: number;
  nextOffset: number | null;
  version: number;
  highlight: string | null;
  previewId: string | null;
  previewClip: ClipSummary | null;
  /** 播放器当前打开的素材（只读：回包永远不改它） */
  playingId: string | null;
}

/**
 * 应用一次 reload 回包。过时（r.seq 不是当前序号，或请求号不是最后发出的那个）→ 返回 null，调用方什么也不改。
 * 当前回包：替换列表；选中项、高亮、播放对象保持不变，只把预览卡片的信息刷新成新回包里同一 ID 的那条。
 */
export function applyReload(cur: LibView, r: SearchResult, current: { seq: number; requestId: string | null }): LibView | null {
  if (r.seq !== current.seq) return null;
  if (current.requestId != null && r.request_id != null && r.request_id !== current.requestId) return null;
  const pc = cur.previewId ? r.items.find((x) => x.id === cur.previewId) : undefined;
  return {
    items: r.items,
    total: r.total,
    counts: r.counts,
    hiddenSel: r.hidden_selected,
    nextOffset: r.next_offset,
    version: r.index_version,
    highlight: cur.highlight,
    previewId: cur.previewId,
    previewClip: pc ?? cur.previewClip,
    playingId: cur.playingId,
  };
}

/** 翻页回包：过时丢弃；当前则追加未出现过的条目（版本变化重新定位，不重复）。 */
export function applyMore(cur: LibView, r: SearchResult, current: { seq: number; requestId: string | null }): LibView | null {
  if (r.seq !== current.seq) return null;
  if (current.requestId != null && r.request_id != null && r.request_id !== current.requestId) return null;
  const have = new Set(cur.items.map((c) => c.id));
  return { ...cur, items: [...cur.items, ...r.items.filter((c) => !have.has(c.id))], nextOffset: r.next_offset, version: r.index_version, total: r.total };
}

/** 首屏：虚拟列表在 scrollTop=0 时渲染的条目 ID（与 Library.svelte 的 first/last 计算一致）。 */
export function firstScreen(items: ClipSummary[], cols: number, rowH: number, viewH: number): string[] {
  const rows = Math.ceil(items.length / cols);
  const last = Math.min(rows, Math.ceil(viewH / rowH) + 2);
  return items.slice(0, last * cols).map((c) => c.id);
}
