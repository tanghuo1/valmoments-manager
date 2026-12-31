// 与 Rust 序列化类型一一对应（往返样例见 src/lib/types.test.ts 与 crates/core 的 JSON 样例）。
// 时间戳超过 JS 安全整数时 Rust 侧写十进制字符串，这里统一按 string | number 接收，计算一律经 pts.ts。

export type Rational = [number, number];
export type Pts = number | string | bigint;
export type Fit = 'stretch' | 'contain' | 'cover';
export type AspectPreset = 'wide16x9' | 'classic4x3' | 'vertical9x16' | 'original';

export interface AppError {
  code: string;
  message: string;
  entity_id?: string | null;
  retryable?: boolean;
  details?: unknown;
}

export interface ClipSummary {
  id: string;
  file_name: string;
  path: string;
  status: string;
  kind: string;
  duration_ms: number | null;
  size: number;
  width: number | null;
  height: number | null;
  time_ms: number | null;
  kills: number;
  kills_manual: boolean;
  type_name: string | null;
  agent: string | null;
  map: string | null;
  mode: string | null;
  score: string | null;
  kda: string | null;
  won: boolean | null;
  favorite: boolean;
  tags: string[];
  note: string | null;
  account_id: string | null;
  account_alias: string | null;
  match_key: string | null;
  media_version: number;
  anchor_ms: number | null;
}

export interface Query {
  seq: number;
  text: string;
  category?: string | null;
  days?: number | null;
  tz_offset_min: number;
  won?: boolean | null;
  match_key?: string | null;
  sort?: string | null;
  offset: number;
  index_version: number;
  after_id?: string | null;
  limit: number;
  /** 第七轮 A：每次查询的请求号，后端原样带回 */
  request_id?: string | null;
}

/** 第七轮 A：后端三段耗时（微秒，后端进程内计时） */
export interface SearchTiming {
  request_id?: string | null;
  recv_us: number;
  search_us: number;
  serialize_us: number;
}

export interface SearchResult {
  seq: number;
  items: ClipSummary[];
  total: number;
  counts: Record<string, number>;
  next_offset: number | null;
  index_version: number;
  hidden_selected: number;
  request_id?: string | null;
  timing?: SearchTiming;
}

export interface VideoInfo {
  index: number;
  codec: string;
  width: number;
  height: number;
  sar: Rational;
  rotation: number;
  time_base: Rational;
  start_pts: number;
  duration_pts: number;
  avg_fps: Rational;
  r_fps: Rational;
  pix_fmt: string;
}

export interface Probe {
  container: string;
  duration_sec: Rational | null;
  size: number;
  video: VideoInfo;
  audio: { index: number; codec: string; sample_rate: number; channels: number } | null;
  audio_offset_sec: Rational | null;
}

export interface OpenClip {
  clip_id: string;
  seq: number;
  url: string;
  media_version: number;
  probe: Probe;
  dar: Rational;
  /** 原始比例标签（Rust 按约分后的 DAR 计算，计入 SAR 与旋转） */
  aspect_label: string;
  display_w: number;
  display_h: number;
  direct_play: boolean;
  has_proxy: boolean;
  note: string | null;
}

export interface FrameAt {
  index_in_window: number;
  start_pts: string;
  end_pts: string;
  start_sec: number;
  end_sec: number;
}

export interface MediaRef {
  id: string;
  path: string;
  clip_id?: string;
  /** 引用里记录的源文件身份（便携工程可据此核对来源） */
  ident?: unknown | null;
  media_version?: number;
  width: number;
  height: number;
  sar: Rational;
  rotation: number;
  time_base: Rational;
  start_pts: Pts;
  duration_pts: Pts;
  fps: Rational;
  video_stream: number;
  audio_stream: number | null;
}

export interface Segment {
  id: string;
  media_id: string;
  in_pts: Pts;
  out_pts: Pts;
  fit: Fit;
  speed: Rational;
  locked: boolean;
  transition: 'cut';
}

export interface OutputSpec {
  width: number;
  height: number;
  sar: Rational;
  fps: Rational;
  container: string;
  codec: string;
  pixel_format: string;
  audio: { codec: string; sample_rate: number; channels: number; missing: string };
}

export interface ProjectV1 {
  version: 1;
  id: string;
  name?: string;
  media: MediaRef[];
  timeline: Segment[];
  output: OutputSpec;
  provenance: { source: string; synthetic: boolean; template: { id: string; version: number; generated_from?: string } | null };
}

export interface Layout {
  canvas: { width: number; height: number };
  fit: Fit;
  scale_w: number;
  scale_h: number;
  crop_x: number;
  crop_y: number;
  pad_x: number;
  pad_y: number;
  upscaled: boolean;
}

export interface PlanSegment {
  segment_id: string;
  media_id: string;
  path: string;
  in_sec: Rational;
  out_sec: Rational;
  duration: Rational;
  layout: Layout;
  first_frame: number;
  frames: number;
  first_sample: number;
  samples: number;
  audio_stream: number | null;
}

export interface RenderPlan {
  project_id: string;
  width: number;
  height: number;
  fps: Rational;
  sample_rate: number;
  channels: number;
  total_duration: Rational;
  total_frames: number;
  total_samples: number;
  segments: PlanSegment[];
  warnings: string[];
}

export interface ProjectView {
  id: string;
  revision: number;
  project: ProjectV1;
  path: string | null;
  dirty: boolean;
  read_only: boolean;
  /** 只读原因（后端统一判定） */
  read_only_reason?: string | null;
  /** 恢复的草稿对不上原路径上的文件：不保存回原位置，可另存为新工程 */
  conflict?: string | null;
  /** 时间线用到、却没有可信来源的素材 ID：确认来源前不能导出 */
  unverified?: string[];
  /** 打开或恢复时额外保全的磁盘草稿 */
  protected?: string[];
  can_undo: boolean;
  can_redo: boolean;
  total_sec: number;
  plan: RenderPlan | null;
  plan_error: string | null;
  upscaled: boolean;
  offline: string[];
  /** 素材库里已被替换或内容已更新的素材 */
  changed: string[];
  autosave_error: string | null;
  saved_current?: string | null;
  /** 第七轮 W1：source_conflict 不为空 = 草稿来源与磁盘工程对不上，恢复后只能查看、编辑、另存 */
  recovery: { key: string; error: string | null; autosave_path: string; autosave_ms: number; file_ms: number | null; segments: number; source_conflict?: string | null } | null;
  /** 第七轮 W3：上次保存登记失败且文件没能还原（真实状态与备份位置） */
  save_issue?: string | null;
}

export interface SlotResult {
  slot: number;
  status: 'filled' | 'locked' | 'missing';
  media_id: string | null;
  reason: string;
  range_sec: [Rational, Rational] | null;
}

export interface Template {
  version: number;
  id: string;
  name: string;
  slots: { required_kills: number | null; before_sec: number; after_sec: number }[];
  output_fps: Rational;
  order: 'slots' | 'best_first_then_time';
}

export interface DraftView {
  project: ProjectView;
  slots: SlotResult[];
  complete: boolean;
}

export interface PlanView {
  plan_id: string;
  plan: RenderPlan;
  estimate_bytes: number;
  free_bytes: number | null;
  encoder: string | null;
  encoder_label: string | null;
  out_dir: string;
  default_name: string;
}

export type JobState =
  | 'queued' | 'running' | 'validating' | 'committing' | 'succeeded'
  | 'cancelling' | 'cancelled' | 'failed' | 'interrupted';

export interface JobSnapshot {
  id: string;
  kind: string;
  state: JobState;
  progress: number;
  request: any;
  result: any;
  error: AppError | null;
  retry_of: string | null;
  seq: number;
  created_ms: number;
  updated_ms: number;
}

export interface JobEvent {
  entity_id: string;
  seq: number;
  stage: JobState;
  progress: number;
  error: AppError | null;
  result: any;
}

export interface Source {
  id: string;
  kind: string;
  root: string;
  origin?: string;
  online?: boolean;
  last_ok_ms: number | null;
  last_error: string | null;
  clips?: number;
}

export interface Bootstrap {
  version: string;
  prefs: Record<string, string>;
  sources: Source[];
  index_version: number;
  clip_count: number;
  unfinished_jobs: JobSnapshot[];
  legacy_config: string | null;
  suggested_dirs: string[];
  tools_ok: boolean;
  tools_error: string | null;
  templates: Template[];
}

export interface PreviewItem {
  old_key: string;
  path: string;
  action: 'new' | 'reuse' | 'conflict' | 'missing';
  clip_id: string | null;
  favorite: boolean;
  kills_override: number | null;
  reason: string | null;
}

export interface ImportPreview {
  id: string;
  manifest_hash: string;
  items: PreviewItem[];
  new: number;
  reuse: number;
  conflict: number;
  missing: number;
  problems: string[];
  dirs: string[];
  prefs: Record<string, string>;
}

export interface FilePlan {
  op_id: string;
  action: 'recycle' | 'copy' | 'move';
  items: { clip_id: string; path: string; size: number; target: string | null; blocked: string | null }[];
  total_bytes: number;
  dest: string | null;
}

export interface ItemResult {
  clip_id: string;
  ok: boolean;
  message: string;
  new_path: string | null;
}

export interface EncoderReport {
  tool_version: string;
  results: { encoder: string; available: boolean; decoded_ok: boolean; millis: number; error: string }[];
}

/** 可找回的草稿：pending=已归档的待处理副本（key 可再次进入）；否则为孤儿会话草稿 */
export interface Recoverable {
  id: string;
  key?: string;
  name: string | null;
  autosave_ms: number;
  saved_path: string | null;
  segments: number;
  pending?: boolean;
  readable?: boolean;
}
