//! 应用状态：单写入数据库连接、内存检索索引、播放会话登记、工程会话、导出计划、任务队列。

use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use vm_core::{AppError, EditSession, RenderPlan};
use vm_library::search::ClipSummary;
use vm_media::{EncoderReport, MediaTools};

pub struct Paths {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub projects: PathBuf,
    pub exports: PathBuf,
    pub shots: PathBuf,
    pub logs: PathBuf,
}

/// 播放会话：只有登记过的 clip_id + 媒体版本能被媒体协议读取。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct MediaEntry {
    pub path: PathBuf,
    pub version: i64,
    pub size: u64,
}

#[derive(Default, Serialize, Clone)]
pub struct MediaStats {
    pub requests: u64,
    pub bytes: u64,
    pub status_206: u64,
    pub status_416: u64,
    pub status_200: u64,
    pub max_chunk: u64,
}

pub struct ProjectSlot {
    pub session: EditSession,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub read_only: bool,
    /// 最近一次自动保存失败的原因（界面必须可见）
    pub autosave_error: Option<String>,
    /// 打开时发现比工程文件新的自动保存草稿，等用户选择
    pub recovery: Option<Recovery>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Recovery {
    pub autosave_path: String,
    pub autosave_ms: i64,
    pub file_ms: Option<i64>,
    pub segments: usize,
}

impl ProjectSlot {
    pub fn new(session: EditSession, path: Option<PathBuf>, dirty: bool) -> Self {
        ProjectSlot { session, path, dirty, read_only: false, autosave_error: None, recovery: None }
    }
}

pub struct AppState {
    pub db: Mutex<Connection>,
    pub index: RwLock<(u64, Arc<Vec<ClipSummary>>)>,
    pub index_dirty: AtomicU64,
    pub media: RwLock<HashMap<String, MediaEntry>>,
    pub media_stats: Mutex<MediaStats>,
    pub projects: Mutex<HashMap<String, ProjectSlot>>,
    pub plans: Mutex<HashMap<String, RenderPlan>>,
    pub queue: vm_jobs::Queue,
    pub tools: Option<MediaTools>,
    pub tools_error: Option<String>,
    pub encoders: Mutex<Option<EncoderReport>>,
    pub paths: Paths,
    pub thumb_sem: Arc<(Mutex<usize>, std::sync::Condvar)>,
    pub playing: std::sync::atomic::AtomicBool,
}

pub type St<'a> = tauri::State<'a, Arc<AppState>>;

impl AppState {
    pub fn tools(&self) -> Result<&MediaTools, AppError> {
        self.tools.as_ref().ok_or_else(|| {
            AppError::new("NO_MEDIA_TOOLS", self.tools_error.clone().unwrap_or_else(|| "缺少 ffmpeg/ffprobe，安装可能不完整".into()))
        })
    }

    /// 重建内存索引（库变化后调用）。返回新版本号。
    pub fn reload_index(&self) -> Result<u64, AppError> {
        let list = {
            let c = self.db.lock().unwrap();
            vm_library::search::load(&c).map_err(db_err)?
        };
        let mut g = self.index.write().unwrap();
        g.0 += 1;
        g.1 = Arc::new(list);
        self.index_dirty.store(0, Ordering::SeqCst);
        Ok(g.0)
    }

    pub fn index(&self) -> (u64, Arc<Vec<ClipSummary>>) {
        let g = self.index.read().unwrap();
        (g.0, g.1.clone())
    }
}

pub fn db_err(e: rusqlite::Error) -> AppError {
    AppError::new("DB", format!("数据库错误：{e}")).retryable()
}

pub fn invalid(msg: impl Into<String>) -> AppError {
    AppError::new(vm_core::codes::INVALID, msg)
}
