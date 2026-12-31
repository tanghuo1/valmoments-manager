// 全局视图状态。高亮项、播放项、勾选项（选片篮）严格分开，各操作只取自己的对象。
import type { Bootstrap, ClipSummary, JobSnapshot, ProjectView } from './types';
import { api, hint, ApiError } from './api';

export type Page = 'library' | 'workbench' | 'templates' | 'export' | 'settings';

export interface Toast {
  id: number;
  text: string;
  kind: 'info' | 'error' | 'ok';
  action?: { label: string; run: () => void };
}

export interface ChoiceOption {
  id: string;
  label: string;
  primary?: boolean;
  danger?: boolean;
}

export interface ConfirmReq {
  title: string;
  body: string;
  items?: string[];
  hidden?: number;
  danger?: boolean;
  ok: string;
  /** 多选弹窗：给出时按选项渲染，「取消」与 Esc 返回 'cancel' */
  options?: ChoiceOption[];
  resolve: (v: boolean) => void;
  choose?: (id: string) => void;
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
  /** 第七轮 A：最近一次搜索框输入的时点（performance.now），作为查询时间线的「提交」 */
  searchAt = 0;
  private tid = 0;

  toast(text: string, kind: Toast['kind'] = 'info', action?: Toast['action']) {
    const id = ++this.tid;
    this.toasts = [...this.toasts, { id, text, kind, action }];
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), kind === 'error' ? 8000 : 4000);
  }

  confirm(r: Omit<ConfirmReq, 'resolve'>): Promise<boolean> {
    return new Promise((resolve) => (this.confirmReq = { ...r, resolve }));
  }

  /** 多选弹窗，返回选中的 id；取消、Esc 或点遮罩返回 'cancel'。 */
  choose(r: { title: string; body: string; options: ChoiceOption[] }): Promise<string> {
    return new Promise((res) => (this.confirmReq = { ...r, ok: '', resolve: (v) => res(v ? 'ok' : 'cancel'), choose: res }));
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

/**
 * 离开当前工程前的统一处理（关闭窗口、打开其他工程、新建工程、重新生成模板草稿）。
 * 保存、放弃、取消三选；取消或 Esc 留在原处；保存失败保留未保存状态与编辑栈；
 * 保存必须带确认时看到的修订号，成功且修订号未变才放行；放弃需要二次确认。
 * 返回 true 表示可以继续离开。
 */
export async function settleProject(action: string, opts: { keepOnDiscard?: boolean } = {}): Promise<boolean> {
  const pv = app.project;
  if (!pv || !pv.dirty) return true;
  const c = await app.choose({
    title: '工程还没保存',
    body: `「${pv.project.name ?? '集锦'}」有未保存的修改。要先保存再${action}吗？`,
    options: [
      { id: 'save', label: `保存并${action}`, primary: true },
      { id: 'discard', label: `不保存${action}`, danger: true },
    ],
  });
  if (c === 'save') {
    const rev = pv.revision;
    try {
      const v = await api.saveProject(pv.id, undefined, rev);
      app.project = v;
      if (v.dirty || v.revision !== rev) {
        app.toast('保存后又有新的修改，请再确认一次', 'error');
        return false;
      }
      return true;
    } catch (e) {
      app.toast(`保存失败，没有${action}：${hint(e)}`, 'error');
      if (e instanceof ApiError && e.code === 'STALE_REVISION') app.project = await api.getProject(pv.id).catch(() => pv);
      return false;
    }
  }
  if (c === 'discard') {
    const sure = await app.confirm({ title: '放弃未保存的修改？', body: '这份工程的修改会丢失，原片不受影响。', ok: `放弃修改并${action}`, danger: true });
    if (!sure) return false;
    // keepOnDiscard：重新生成模板草稿时旧草稿仍作为锁定片段的来源，后端保留它，只是不再是当前工程
    if (!opts.keepOnDiscard) {
      await api.closeProject(pv.id, true).catch(() => {});
      if (app.project?.id === pv.id) app.project = null;
    }
    return true;
  }
  return false;
}
