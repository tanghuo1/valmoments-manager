// 全局视图状态。高亮项、播放项、勾选项（选片篮）严格分开，各操作只取自己的对象。
import type { Bootstrap, ClipSummary, JobSnapshot, ProjectView } from './types';

export type Page = 'library' | 'workbench' | 'templates' | 'export' | 'settings';

export interface Toast {
  id: number;
  text: string;
  kind: 'info' | 'error' | 'ok';
  action?: { label: string; run: () => void };
}

export interface ConfirmReq {
  title: string;
  body: string;
  items?: string[];
  hidden?: number;
  danger?: boolean;
  ok: string;
  resolve: (v: boolean) => void;
}

class AppState {
  page = $state<Page>('library');
  boot = $state<Bootstrap | null>(null);
  /** 高亮（键盘/单击焦点）——Delete 只作用于它 */
  highlight = $state<string | null>(null);
  /** 右侧预览的素材——单片导出只取它 */
  previewId = $state<string | null>(null);
  previewClip = $state<ClipSummary | null>(null);
  /** 选片篮：按加入顺序；批量操作与「制作集锦」只取它 */
  basket = $state<string[]>([]);
  basketInfo = $state<Record<string, ClipSummary>>({});
  /** 每段素材的保留区间（源 PTS 字符串），在快剪页与工作台间沿用 */
  ranges = $state<Record<string, { in: string; out: string }>>({});
  aspect = $state<'stretch' | 'original'>('stretch');
  outHeight = $state(720);
  project = $state<ProjectView | null>(null);
  jobs = $state<JobSnapshot[]>([]);
  jobsOpen = $state(false);
  toasts = $state<Toast[]>([]);
  confirmReq = $state<ConfirmReq | null>(null);
  indexVersion = $state(0);
  narrow = $state<'wide' | 'mid' | 'narrow'>('wide');
  /** 窄窗：素材与预览分页面 */
  narrowShowPreview = $state(false);
  search = $state('');
  private tid = 0;

  toast(text: string, kind: Toast['kind'] = 'info', action?: Toast['action']) {
    const id = ++this.tid;
    this.toasts = [...this.toasts, { id, text, kind, action }];
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), kind === 'error' ? 8000 : 4000);
  }

  confirm(r: Omit<ConfirmReq, 'resolve'>): Promise<boolean> {
    return new Promise((resolve) => (this.confirmReq = { ...r, resolve }));
  }

  toggleBasket(c: ClipSummary) {
    if (this.basket.includes(c.id)) {
      this.basket = this.basket.filter((x) => x !== c.id);
    } else {
      this.basket = [...this.basket, c.id];
      this.basketInfo = { ...this.basketInfo, [c.id]: c };
    }
  }
  addBasket(list: ClipSummary[]) {
    const add = list.filter((c) => !this.basket.includes(c.id));
    this.basket = [...this.basket, ...add.map((c) => c.id)];
    const info = { ...this.basketInfo };
    for (const c of add) info[c.id] = c;
    this.basketInfo = info;
  }
}

export const app = new AppState();
