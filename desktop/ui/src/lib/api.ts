// 统一的后端调用入口。组件不拼媒体命令、不直接改数据库，只调这里。
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type * as T from './types';

export class ApiError extends Error {
  code: string;
  entity_id?: string | null;
  retryable: boolean;
  details?: unknown;
  constructor(e: T.AppError) {
    super(e.message);
    this.code = e.code;
    this.entity_id = e.entity_id;
    this.retryable = !!e.retryable;
    this.details = e.details;
  }
}

async function call<R>(cmd: string, args?: Record<string, unknown>): Promise<R> {
  try {
    return await invoke<R>(cmd, args);
  } catch (e: any) {
    if (e && typeof e === 'object' && 'code' in e) throw new ApiError(e as T.AppError);
    throw new ApiError({ code: 'IPC', message: String(e) });
  }
}

/** 面向玩家的下一步提示 */
export function hint(e: unknown): string {
  const err = e instanceof ApiError ? e : null;
  if (!err) return String(e);
  const next: Record<string, string> = {
    SOURCE_OFFLINE: '请连接存放录像的磁盘，或在设置里重新添加目录。',
    STALE_REVISION: '内容已更新，已为你重新加载，请再操作一次。',
    UNSUPPORTED_STREAM: '这个视频的编码暂不支持预览，可尝试生成预览代理。',
    NO_ENCODER: '显卡编码不可用，可在导出设置里改用 CPU 编码后重试。',
    DISK_FULL: '目标盘空间不足，请换一个输出目录或清理空间。',
    OUTPUT_CHANGED: '输出文件已变化，请重新导出。',
    CANCELLED: '已取消。',
  };
  return next[err.code] ? `${err.message}。${next[err.code]}` : err.message;
}

export const api = {
  bootstrap: () => call<T.Bootstrap>('bootstrap'),
  listSources: () => call<T.Source[]>('list_sources'),
  addSource: (path: string, kind = 'clip_dir') => call<string>('add_source', { path, kind }),
  removeSource: (id: string) => call<void>('remove_source', { id }),
  rescan: (sourceId: string | null = null) => call<string>('rescan', { sourceId }),
  setPref: (key: string, value: string) => call<void>('set_pref', { key, value }),
  renameAccount: (accountId: string, alias: string) => call<void>('rename_account', { accountId, alias }),
  search: (query: T.Query, selected: string[]) => call<T.SearchResult>('search_clips', { query, selected }),
  getClips: (ids: string[]) => call<T.ClipSummary[]>('get_clips', { ids }),
  openClip: (clipId: string, seq: number, useProxy = false) => call<T.OpenClip>('open_clip', { clipId, seq, useProxy }),
  makeProxy: (clipId: string) => call<string>('make_proxy', { clipId }),
  setPlaying: (playing: boolean) => call<void>('set_playing', { playing }),
  mediaStats: () => call<any>('media_stats'),
  resolveFrame: (clipId: string, pts: string, step: 'at' | 'next' | 'prev') => call<T.FrameAt>('resolve_frame', { clipId, pts, step }),
  captureFrame: (clipId: string, sec: number, stretchW?: number, stretchH?: number) => call<string>('capture_frame', { clipId, sec, stretchW, stretchH }),
  revealPath: (path: string) => call<void>('reveal_path', { path }),
  revealClip: (clipId: string) => call<void>('reveal_clip', { clipId }),
  setAnnotation: (clipId: string, change: Record<string, unknown>) => call<any>('set_annotation', { clipId, change }),
  setTags: (clipIds: string[], add: string[], remove: string[]) => call<void>('set_tags', { clipIds, add, remove }),
  planFiles: (clipIds: string[], action: 'recycle' | 'copy' | 'move', dest?: string) => call<T.FilePlan>('plan_files', { clipIds, action, dest }),
  applyFiles: (plan: T.FilePlan) => call<T.ItemResult[]>('apply_files', { plan }),
  duplicates: () => call<any[]>('find_duplicates'),
  storageStats: () => call<any>('storage_stats'),
  clearCache: () => call<any>('clear_cache'),
  previewImport: (kind: 'config' | 'manifest', path?: string) => call<T.ImportPreview>('preview_import', { req: { kind, path } }),
  commitImport: (kind: 'config' | 'manifest', preview: T.ImportPreview, path?: string) => call<T.ImportPreview>('commit_import', { req: { kind, path }, preview }),
  newProject: (req: { items: { clip_id: string; in_pts?: string; out_pts?: string; fit?: T.Fit }[]; aspect?: T.AspectPreset; fps?: number; width?: number; height?: number; name?: string }) =>
    call<T.ProjectView>('new_project', { req }),
  getProject: (id: string) => call<T.ProjectView>('get_project', { id }),
  applyEdit: (id: string, expectedRevision: number, edit: Record<string, unknown>) => call<T.ProjectView>('apply_edit', { id, expectedRevision, edit }),
  addToProject: (id: string, expectedRevision: number, items: { clip_id: string; in_pts?: string; out_pts?: string; fit?: T.Fit }[], index?: number) =>
    call<T.ProjectView>('add_to_project', { id, expectedRevision, items, index }),
  undo: (id: string, expectedRevision: number) => call<T.ProjectView>('undo_project', { id, expectedRevision }),
  redo: (id: string, expectedRevision: number) => call<T.ProjectView>('redo_project', { id, expectedRevision }),
  saveProject: (id: string, path?: string, expectedRevision?: number) => call<T.ProjectView>('save_project', { id, path, expectedRevision }),
  saveProjectAs: (id: string, name: string) => call<T.ProjectView>('save_project_as', { id, name }),
  openProject: (path: string) => call<T.ProjectView>('open_project', { path }),
  listProjects: () => call<{ id: string; path: string; name: string | null; updated_ms: number }[]>('list_projects'),
  closeProject: (id: string, discard: boolean) => call<void>('close_project', { id, discard }),
  resolveRecovery: (id: string, action: 'restore' | 'discard' | 'later' | 'retry_archive', expectedRevision?: number) => call<T.ProjectView>('resolve_recovery', { id, action, expectedRevision }),
  listRecoverable: () => call<T.Recoverable[]>('list_recoverable'),
  reopenPending: (key: string) => call<T.ProjectView>('reopen_pending', { key }),
  openAutosave: (id: string) => call<T.ProjectView>('open_autosave', { id }),
  replaceSegment: (id: string, expectedRevision: number, segmentId: string, item: { clip_id: string; in_pts?: string; out_pts?: string }) =>
    call<T.ProjectView>('replace_segment', { id, expectedRevision, segmentId, item }),
  /** confirmToken：后端在 RECONNECT_STALE 里给出的一次性确认凭据（只对当时展示的那个候选文件有效） */
  reconnectMedia: (id: string, expectedRevision: number, mediaId: string, newPath: string, force: boolean, confirmToken: string | null = null) =>
    call<T.ProjectView>('reconnect_media', { id, expectedRevision, mediaId, newPath, force, confirmToken }),
  /** 第七轮 W5：高风险重连时后端对所选文件做完整内容核对；等待期间轮询进度（已读字节, 总字节），可取消 */
  reconnectCheckProgress: () => call<[number, number]>('reconnect_check_progress'),
  cancelReconnectCheck: () => call<void>('cancel_reconnect_check'),
  draftTemplate: (templateId: string, clipIds: string[], baseProject?: string) =>
    call<T.DraftView>('draft_template', { req: { template_id: templateId, clip_ids: clipIds, base_project: baseProject } }),
  planExport: (req: Record<string, unknown>) => call<T.PlanView>('plan_export', { req }),
  queueExport: (req: { plan_id: string; request_id: string; out_dir: string; name: string; encoder?: string }) => call<string>('queue_export', { req }),
  listJobs: () => call<T.JobSnapshot[]>('list_jobs'),
  cancelJob: (id: string) => call<T.JobSnapshot>('cancel_job', { id }),
  retryJob: (id: string) => call<string>('retry_job', { id }),
  encoderReport: (refresh: boolean) => call<T.EncoderReport | null>('encoder_report', { refresh }),
  appInfo: () => call<any>('app_info'),
};

export function onJob(cb: (e: T.JobEvent) => void): Promise<UnlistenFn> {
  return listen<T.JobEvent>('job', (ev) => cb(ev.payload));
}
export function onLibrary(cb: (e: { index_version: number; count: number }) => void): Promise<UnlistenFn> {
  return listen<{ index_version: number; count: number }>('library', (ev) => cb(ev.payload));
}

export function thumbUrl(c: { id: string; media_version: number }, w = 320, tMs = -1): string {
  const base = navigator.userAgent.includes('Windows') ? 'http://vmthumb.localhost' : 'vmthumb://localhost';
  return `${base}/${c.id}?v=${c.media_version}&w=${w}&t=${tMs}`;
}

/** 请求 ID（防重复提交）。非安全上下文没有 crypto.randomUUID 时用 getRandomValues。 */
export function uid(): string {
  if (typeof crypto.randomUUID === 'function') return crypto.randomUUID();
  const b = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
}
