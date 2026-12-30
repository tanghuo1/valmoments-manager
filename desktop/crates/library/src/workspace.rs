//! 打开中的工程（会话槽）与它们的写入许可、草稿保护。应用命令（src-tauri/commands.rs）只调用这里的入口，
//! 测试用真实临时目录、SQLite 与重建的状态走同一套代码。
//!
//! 规则：
//! - 打开前检查 `guard_session`：普通打开、从恢复列表直接进入、重启后选历史版本都调用。磁盘上的会话草稿
//!   与这次要打开的基准内容不同（不看修改时间）、读不了、损坏或来自新格式 → 先原样移到待恢复目录；
//!   移不动 → 工程只读并给出原因。
//! - 恢复 `resolve_recovery(restore)`：写入 B 之前，磁盘上尚未归档的会话草稿与内存里的新编辑都先保全
//!   （按内容去重）；写 B 失败则把刚移走的磁盘草稿放回原处。
//! - 写入许可 `ensure_writable`：只读工程拒绝编辑、撤销重做、保存到原路径、重连、恢复；只能重试归档或另存为新工程。

use crate::drafts::{sha, DraftProbe, DraftStore, Pending};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::path::{Path, PathBuf};
use vm_core::{EditSession, ProjectV1};

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Recovery {
    /// 待处理副本的键（已归档到 pending，之后的保存不会动它）；空表示归档失败
    pub key: String,
    /// 归档失败的原因，或需要提醒的情况（此时工程以只读打开，原草稿留在原处）
    pub error: Option<String>,
    pub autosave_path: String,
    pub autosave_ms: i64,
    pub file_ms: Option<i64>,
    pub segments: usize,
}

/// 只读原因（界面与后端一致显示）
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "kind", content = "message")]
pub enum ReadOnly {
    /// 磁盘上有一份草稿没能移到安全位置：原位写入会覆盖它
    ArchiveFailed(String),
}

impl ReadOnly {
    pub fn message(&self) -> String {
        match self {
            ReadOnly::ArchiveFailed(m) => format!("工程只读：{m}。可以重试归档，或另存为新工程"),
        }
    }
}

pub struct Slot {
    pub session: EditSession,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub read_only: Option<ReadOnly>,
    /// 最近一次自动保存失败的原因（界面必须可见）
    pub autosave_error: Option<String>,
    /// 打开时发现与工程文件不同的草稿，等用户选择
    pub recovery: Option<Recovery>,
    /// 本会话最后写入（或明确接管）的会话草稿摘要
    pub autosave_sha: Option<String>,
    /// 最近一次「恢复草稿」前把当前编辑另存成的待处理副本键（界面提示可找回）
    pub saved_current: Option<String>,
    /// 打开或恢复时额外保全的磁盘草稿键（界面提示）
    pub protected: Vec<String>,
    /// 这个会话可以覆盖的磁盘文件：打开或上次保存时它的规范路径、工程 ID、内容摘要与文件身份。
    /// 保存到原路径前核对磁盘上仍是这一份；没有可靠基准（恢复的草稿对不上原文件）时为空。
    pub baseline: Option<Baseline>,
    /// 恢复的草稿与原路径上的文件对不上（另一个工程、被外部修改、读不了、新格式、路径丢失）：
    /// 不绑定原路径，草稿保留，只能另存为新工程（或继续编辑、导出）
    pub conflict: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Baseline {
    pub path: PathBuf,
    pub project_id: String,
    pub sha: String,
    pub ident: Option<vm_core::SourceIdent>,
}

/// 读一个工程文件作为覆盖基准：返回工程与基准（同一次读取的字节）。
fn read_with_baseline(path: &Path) -> Result<(ProjectV1, Baseline), OpenError> {
    let bytes = std::fs::read(path).map_err(|e| OpenError::Io(format!("无法读取工程：{e}")))?;
    let text = String::from_utf8(bytes.clone()).map_err(|_| OpenError::Invalid("工程文件不是有效的文本".into()))?;
    let p = match ProjectV1::from_json(&text) {
        Ok(p) => p,
        Err(vm_core::project::ProjectError::NewerVersion(v)) => return Err(OpenError::Newer(v)),
        Err(e) => return Err(OpenError::Invalid(format!("工程文件无效：{e}"))),
    };
    let b = Baseline { path: canon(path), project_id: p.id.clone(), sha: sha(&bytes), ident: crate::identity::capture(path) };
    Ok((p, b))
}

/// 规范路径（存在时取真实路径，否则取绝对路径），用于比较「是不是同一个目标」
pub fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()))
}

impl Slot {
    pub fn new(session: EditSession, path: Option<PathBuf>, dirty: bool) -> Self {
        Slot {
            session,
            path,
            dirty,
            read_only: None,
            autosave_error: None,
            recovery: None,
            autosave_sha: None,
            saved_current: None,
            protected: vec![],
            baseline: None,
            conflict: None,
        }
    }
    /// 写入许可：只读时返回原因
    pub fn ensure_writable(&self) -> Result<(), String> {
        match &self.read_only {
            Some(r) => Err(r.message()),
            None => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpenError {
    Io(String),
    Invalid(String),
    Newer(u32),
}

fn mtime_ms(p: &Path) -> Option<i64> {
    std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as i64)
}

/// 打开前检查结果
pub enum Guard {
    /// 没有需要保全的磁盘草稿
    Clean,
    /// 磁盘草稿已移到待恢复目录
    Archived { pending: Pending, note: Option<String>, draft_ms: i64, segments: usize },
    /// 移不动：原位写入会覆盖它
    Failed { reason: String, draft_ms: i64, segments: usize },
}

/// 打开前检查：磁盘会话草稿不是 `reference`（也不是本会话 `owned_sha` 写的那份）→ 原样归档。
pub fn guard_session(store: &DraftStore, id: &str, reference: &ProjectV1, owned_sha: Option<&str>) -> Guard {
    let (segments, draft_ms, note) = match store.probe_session(id) {
        DraftProbe::None => return Guard::Clean,
        DraftProbe::Readable { project, ms, sha: h } => {
            if &project == reference || owned_sha == Some(h.as_str()) {
                return Guard::Clean;
            }
            (project.timeline.len(), ms.unwrap_or(0), None)
        }
        DraftProbe::Unreadable { reason } => (0, 0, Some(format!("发现读不了的草稿（{reason}）"))),
        DraftProbe::Corrupt { reason, .. } => (0, 0, Some(format!("发现无法解析的草稿（{reason}），已原样保存，不会被覆盖"))),
        DraftProbe::Newer { version, .. } => (0, 0, Some(format!("发现由更新的程序写的草稿（格式 {version}），已原样保存，不会被覆盖"))),
    };
    let src = if note.is_some() { "unreadable" } else { "autosave" };
    match store.archive_session(id, src) {
        Ok(Some(pending)) => Guard::Archived { pending, note, draft_ms, segments },
        Ok(None) => Guard::Clean,
        Err(e) => Guard::Failed { reason: format!("无法把草稿移到安全位置（{e}）"), draft_ms, segments },
    }
}

fn apply_guard(store: &DraftStore, slot: &mut Slot, g: Guard, show_as_recovery: bool) {
    let id = slot.session.project().id.clone();
    let fm = slot.path.as_deref().and_then(mtime_ms);
    match g {
        Guard::Clean => {}
        Guard::Archived { pending, note, draft_ms, segments } => {
            if show_as_recovery {
                slot.recovery = Some(Recovery {
                    key: pending.key,
                    error: note,
                    autosave_path: pending.path,
                    autosave_ms: draft_ms,
                    file_ms: fm,
                    segments,
                });
            } else {
                slot.protected.push(pending.key);
            }
        }
        Guard::Failed { reason, draft_ms, segments } => {
            slot.read_only = Some(ReadOnly::ArchiveFailed(reason.clone()));
            if slot.recovery.is_none() {
                slot.recovery = Some(Recovery {
                    key: String::new(),
                    error: Some(format!("{reason}，工程以只读打开以免覆盖它")),
                    autosave_path: store.session_path(&id).to_string_lossy().to_string(),
                    autosave_ms: draft_ms,
                    file_ms: fm,
                    segments,
                });
            }
        }
    }
}

#[allow(dead_code)]
fn read_project(path: &Path) -> Result<ProjectV1, OpenError> {
    let text = std::fs::read_to_string(path).map_err(|e| OpenError::Io(format!("无法读取工程：{e}")))?;
    match ProjectV1::from_json(&text) {
        Ok(p) => Ok(p),
        Err(vm_core::project::ProjectError::NewerVersion(v)) => Err(OpenError::Newer(v)),
        Err(e) => Err(OpenError::Invalid(format!("工程文件无效：{e}"))),
    }
}

/// 普通打开工程文件。
pub fn open_file(store: &DraftStore, path: &Path) -> Result<Slot, OpenError> {
    let (project, base) = read_with_baseline(path)?;
    let id = project.id.clone();
    let mut slot = Slot::new(EditSession::new(project), Some(path.to_path_buf()), false);
    slot.baseline = Some(base);
    let g = guard_session(store, &id, slot.session.project(), None);
    apply_guard(store, &mut slot, g, true);
    Ok(slot)
}

/// 已保存工程的路径（SQLite projects 表）
pub fn saved_path(conn: &Connection, id: &str) -> Option<PathBuf> {
    conn.query_row("SELECT path FROM projects WHERE id=?1", params![id], |r| r.get::<_, String>(0))
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

/// 从恢复列表直接进入待恢复副本 `key`（工程未打开时）：以已保存的工程文件（没有则以副本本身）为基准打开，
/// 先做打开前检查——磁盘上较新的会话草稿 C 会被保全为另一份待恢复副本，不会被之后的恢复或自动保存覆盖。
pub fn reopen_pending(store: &DraftStore, conn: &Connection, key: &str) -> Result<Slot, OpenError> {
    let pd = store.find_pending(key).ok_or_else(|| OpenError::Io("这份草稿已不存在".into()))?;
    let saved = saved_path(conn, &pd.project_id);
    let mut slot = match &saved {
        Some(f) => {
            let (p, base) = read_with_baseline(f)?;
            if p.id != pd.project_id {
                // 原路径上已是另一个工程：不绑定，以草稿本身为基础打开（未保存）
                let p = store.load_pending(key).map_err(OpenError::Io)?;
                let mut s = Slot::new(EditSession::new(p), None, true);
                s.conflict = Some(format!("原位置上的文件已是另一个工程（{}），草稿仍保留；请另存为新工程", base.project_id));
                s
            } else {
                let mut s = Slot::new(EditSession::new(p), Some(f.clone()), false);
                s.baseline = Some(base);
                s
            }
        }
        None => {
            let p = store.load_pending(key).map_err(OpenError::Io)?;
            Slot::new(EditSession::new(p), None, true)
        }
    };
    let g = guard_session(store, &pd.project_id, slot.session.project(), None);
    apply_guard(store, &mut slot, g, false);
    if slot.read_only.is_none() {
        slot.recovery = Some(pending_recovery(&pd, saved.as_deref().and_then(mtime_ms)));
    }
    Ok(slot)
}

pub fn pending_recovery(pd: &Pending, file_ms: Option<i64>) -> Recovery {
    Recovery {
        key: pd.key.clone(),
        error: None,
        autosave_path: pd.path.clone(),
        autosave_ms: pd.draft_ms.unwrap_or(pd.archived_ms),
        file_ms,
        segments: pd.segments,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecoveryError {
    Stale,
    Io(String),
    ReadOnly(String),
}

/// 处理恢复提示：restore / discard / later / retry_archive。
pub fn resolve_recovery(store: &DraftStore, slot: &mut Slot, action: &str, expected_revision: Option<u64>) -> Result<(), RecoveryError> {
    let id = slot.session.project().id.clone();
    if action == "retry_archive" {
        // 只读（归档失败）时重试：成功后解除只读，提示变成普通恢复选择
        if slot.read_only.is_none() {
            return Ok(());
        }
        let reference = slot.session.project().clone();
        match guard_session(store, &id, &reference, slot.autosave_sha.as_deref()) {
            Guard::Failed { reason, .. } => return Err(RecoveryError::Io(reason)),
            g => {
                slot.read_only = None;
                slot.recovery = None;
                apply_guard(store, slot, g, true);
            }
        }
        return Ok(());
    }
    let Some(rec) = slot.recovery.clone() else { return Ok(()) };
    if rec.key.is_empty() {
        if action != "later" {
            return Err(RecoveryError::ReadOnly(rec.error.unwrap_or_else(|| "草稿未能归档".into())));
        }
        slot.recovery = None;
        return Ok(());
    }
    match action {
        "restore" => {
            if let Err(m) = slot.ensure_writable() {
                return Err(RecoveryError::ReadOnly(m));
            }
            let er = expected_revision.unwrap_or(slot.session.revision());
            let protect = slot.dirty || slot.session.can_undo();
            let r = store.restore_pending(&slot.session, er, protect, &rec.key, slot.autosave_sha.as_deref()).map_err(|e| match e {
                crate::drafts::RestoreError::Stale => RecoveryError::Stale,
                crate::drafts::RestoreError::Io(m) => RecoveryError::Io(m),
            })?;
            slot.session = EditSession::new(r.project);
            slot.dirty = true;
            slot.autosave_sha = Some(r.session_sha);
            slot.autosave_error = None;
            slot.recovery = None;
            slot.saved_current = r.saved_current.map(|p| p.key);
            slot.protected.extend(r.protected_disk.map(|p| p.key));
        }
        "discard" => {
            store.remove_pending(&rec.key);
            slot.recovery = None;
        }
        _ => slot.recovery = None,
    }
    Ok(())
}

/// 自动保存（只读时不写）
pub fn autosave(store: &DraftStore, slot: &mut Slot) -> Result<(), String> {
    if slot.read_only.is_some() {
        return Ok(());
    }
    let h = store.write_session(slot.session.project()).map_err(|e| format!("自动保存失败：{e}"))?;
    // 记下这份草稿基于哪一个磁盘文件（崩溃后找回时据此判断原路径是否仍是同一份）
    store.write_session_base(&slot.session.project().id, &h, slot.baseline.as_ref().map(|b| (b.path.as_path(), b.sha.as_str())));
    slot.autosave_sha = Some(h);
    Ok(())
}

/// 保存到原路径或指定路径前的检查：只读时一律拒绝（另存为新工程走 save_as，生成新 ID）。
pub fn check_save(slot: &Slot) -> Result<(), String> {
    slot.ensure_writable()
}

/// 另存为新工程：新 ID、新槽；原槽（含只读状态）不变。
pub fn save_as_copy(slot: &Slot, new_id: &str, name: &str) -> Slot {
    let mut p = slot.session.project().clone();
    p.id = new_id.to_string();
    p.name = Some(name.to_string());
    Slot::new(EditSession::new(p), None, true)
}

/// 直接打开会话草稿（崩溃找回）：由本会话接管这份草稿。只有在能证明原路径上仍是草稿当初所基于的那份文件
/// （同一工程 ID、内容摘要与草稿记录的基准一致）时才绑定原路径；否则不绑定，记下冲突原因，草稿保留。
pub fn open_session_draft(store: &DraftStore, conn: &Connection, id: &str) -> Result<Slot, OpenError> {
    let auto = store.session_path(id);
    let t = std::fs::read_to_string(&auto).map_err(|e| OpenError::Io(format!("草稿不可读：{e}")))?;
    let p = ProjectV1::from_json(&t).map_err(|e| OpenError::Invalid(format!("草稿无效：{e}")))?;
    let draft_sha = sha(t.as_bytes());
    let recorded: Option<String> = conn.query_row("SELECT path FROM projects WHERE id=?1", params![id], |r| r.get::<_, String>(0)).ok();
    let mut slot = Slot::new(EditSession::new(p), None, true);
    slot.autosave_sha = Some(draft_sha.clone());
    let Some(rec) = recorded else { return Ok(slot) }; // 从未保存过：没有原路径，保存时新建
    let rec = PathBuf::from(rec);
    let verdict: Result<Baseline, String> = (|| {
        if !rec.is_file() {
            return Err("原路径上的工程文件不在了（可能已移动、删除或换了盘）".to_string());
        }
        let (fp, base) = match read_with_baseline(&rec) {
            Ok(x) => x,
            Err(OpenError::Newer(v)) => return Err(format!("原路径上的工程由更新的程序写入（格式 {v}）")),
            Err(OpenError::Invalid(m)) | Err(OpenError::Io(m)) => return Err(format!("原路径上的工程读不了（{m}）")),
        };
        if fp.id != id {
            return Err(format!("原路径上的文件已是另一个工程（{}）", fp.id));
        }
        match store.read_session_base(id) {
            Some((bsha, bpath, base_sha)) if bsha == draft_sha && canon(Path::new(&bpath)) == base.path && base_sha == base.sha => Ok(base),
            Some((bsha, _, _)) if bsha == draft_sha => Err("原路径上的工程在草稿之后被修改或替换过".to_string()),
            _ => Err("无法确认草稿基于原路径上的哪一份文件".to_string()),
        }
    })();
    match verdict {
        Ok(base) => {
            slot.path = Some(rec);
            slot.baseline = Some(base);
        }
        Err(why) => slot.conflict = Some(format!("{why}。为免覆盖，草稿不会保存回原位置；可以另存为新工程，草稿仍保留")),
    }
    Ok(slot)
}

#[derive(Debug)]
pub enum SaveError {
    ReadOnly(String),
    /// 原文件在打开后变了、不是同一个工程、或草稿没有可靠基准
    Conflict(String),
    /// 新目标已存在（不覆盖抢先出现的文件）
    Exists(String),
    Io(std::io::Error),
    Db(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::ReadOnly(m) | SaveError::Conflict(m) | SaveError::Exists(m) | SaveError::Db(m) => write!(f, "{m}"),
            SaveError::Io(e) => write!(f, "保存失败（草稿仍保留）：{e}"),
        }
    }
}

static SAVE_TARGETS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

struct TargetLock(PathBuf);
impl Drop for TargetLock {
    fn drop(&mut self) {
        SAVE_TARGETS.lock().unwrap().retain(|p| p != &self.0);
    }
}
fn lock_target(p: &Path) -> Result<TargetLock, SaveError> {
    let mut g = SAVE_TARGETS.lock().unwrap();
    if g.iter().any(|x| x == p) {
        return Err(SaveError::Conflict("同一个文件正在保存，请稍后再试".into()));
    }
    g.push(p.to_path_buf());
    Ok(TargetLock(p.to_path_buf()))
}

thread_local! {
    /// 测试注入（仅当前线程）：在文件写好之后、数据库登记之前失败
    pub static FAIL_AFTER_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 写入工程文件并登记到 projects 表（字符串错误，兼容旧调用）。
pub fn save(store: &DraftStore, conn: &Connection, slot: &mut Slot, target: &Path, now_ms: i64) -> Result<(), String> {
    save_detailed(store, conn, slot, target, now_ms).map_err(|e| e.to_string())
}

/// 统一的保存服务（快捷键、按钮、关闭时保存、另存、各种恢复后的保存都走这里）：
/// 1. 只读拒绝；有冲突（草稿对不上原文件）拒绝保存到任何「同工程」位置以外的覆盖；
/// 2. 目标是基准文件 → 磁盘上必须仍是基准那一份（内容摘要一致）；目标是新位置 → 目标必须不存在；
/// 3. 同一目标串行；临时文件写完 fsync，覆盖前把旧文件备份到 `<草稿目录>/replaced/`，再核对一次后替换；
///    新目标用「不覆盖」的方式落盘；
/// 4. 登记数据库失败 → 把文件恢复原状（还原备份或删除新建的文件），会话保持未保存；
/// 5. 全部成功后才标记已保存、更新基准、清理本会话写的草稿。
pub fn save_detailed(store: &DraftStore, conn: &Connection, slot: &mut Slot, target: &Path, now_ms: i64) -> Result<(), SaveError> {
    check_save(slot).map_err(SaveError::ReadOnly)?;
    if let Some(c) = &slot.conflict {
        return Err(SaveError::Conflict(c.clone()));
    }
    let tc = canon(target);
    let _lock = lock_target(&tc)?;
    // 同一个目标：规范路径相同；或（Windows 短名/长名等写法不同）磁盘上就是基准记录的那个文件（卷号 + 文件号）
    let same_file = |b: &Baseline| {
        b.path == tc
            || (target.exists()
                && matches!((&b.ident, crate::identity::capture(target)), (Some(x), Some(y))
                    if x.volume_id.is_some() && x.file_id.is_some() && x.volume_id == y.volume_id && x.file_id == y.file_id))
    };
    let over = slot.baseline.as_ref().filter(|b| same_file(b)).cloned();
    match &over {
        Some(b) => {
            let cur =
                std::fs::read(target).map_err(|_| SaveError::Conflict("原工程文件已不在（可能被移动或删除），请另存为新工程".into()))?;
            if sha(&cur) != b.sha {
                return Err(SaveError::Conflict("原工程文件在打开后被修改或替换过，为免覆盖未保存；可以另存为新工程".into()));
            }
        }
        None => {
            if target.exists() {
                return Err(SaveError::Exists(format!("目标位置已有文件「{}」，不会覆盖；请换一个名字另存", target.display())));
            }
        }
    }
    let p = slot.session.project().clone();
    let json = p.to_json_pretty();
    let dir = target.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir).map_err(SaveError::Io)?;
    let tmp = dir.join(format!(
        ".{}.saving-{}-{}",
        target.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default(),
        std::process::id(),
        now_ms
    ));
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(SaveError::Io)?;
        f.write_all(json.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            SaveError::Io(e)
        })?;
    }
    let backup = match &over {
        Some(b) => {
            let bdir = store.root.join("replaced");
            std::fs::create_dir_all(&bdir).map_err(SaveError::Io)?;
            let bk = bdir.join(format!("{}-{}.vmproj", p.id, now_ms));
            std::fs::copy(target, &bk).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                SaveError::Io(e)
            })?;
            // 替换前最后核对：仍是基准那一份
            if std::fs::read(target).map(|x| sha(&x)).ok().as_deref() != Some(b.sha.as_str()) {
                let _ = std::fs::remove_file(&tmp);
                let _ = std::fs::remove_file(&bk);
                return Err(SaveError::Conflict("原工程文件在保存过程中被修改，未保存".into()));
            }
            std::fs::rename(&tmp, target).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                let _ = std::fs::remove_file(&bk);
                SaveError::Io(e)
            })?;
            Some(bk)
        }
        None => {
            // 不覆盖：目标若被抢先创建，硬链接失败
            let r = std::fs::hard_link(&tmp, target);
            let _ = std::fs::remove_file(&tmp);
            if let Err(e) = r {
                return Err(if e.kind() == std::io::ErrorKind::AlreadyExists {
                    SaveError::Exists(format!("目标位置已有文件「{}」，不会覆盖", target.display()))
                } else {
                    SaveError::Io(e)
                });
            }
            None
        }
    };
    let undo_file = |why: SaveError| {
        match &backup {
            Some(bk) => {
                let _ = std::fs::rename(bk, target);
            }
            None => {
                let _ = std::fs::remove_file(target);
            }
        }
        why
    };
    if FAIL_AFTER_WRITE.with(|f| f.get()) {
        return Err(undo_file(SaveError::Db("登记失败（测试注入），工程文件已恢复原状，草稿仍保留".into())));
    }
    if let Err(e) = conn.execute(
        "INSERT INTO projects(id, path, name, updated_ms) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET path=excluded.path, name=excluded.name, updated_ms=excluded.updated_ms",
        params![p.id, target.to_string_lossy(), p.name, now_ms],
    ) {
        return Err(undo_file(SaveError::Db(format!("数据库错误：{e}（工程文件已恢复原状，草稿仍保留）"))));
    }
    if let Some(bk) = &backup {
        prune_backups(&store.root.join("replaced"), &p.id, bk);
    }
    store.clear_session(&p.id, slot.autosave_sha.as_deref());
    slot.path = Some(target.to_path_buf());
    slot.baseline = Some(Baseline {
        path: canon(target),
        project_id: p.id.clone(),
        sha: sha(json.as_bytes()),
        ident: crate::identity::capture(target),
    });
    slot.dirty = false;
    slot.recovery = None;
    slot.autosave_sha = None;
    Ok(())
}

/// 被覆盖前的旧文件只保留最近 5 份
fn prune_backups(dir: &Path, id: &str, keep: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{id}-"))))
        .collect();
    v.sort();
    while v.len() > 5 {
        let x = v.remove(0);
        if x != keep {
            let _ = std::fs::remove_file(x);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vm_core::edit::Edit;

    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");

    struct Env {
        d: PathBuf,
    }
    impl Env {
        fn new(tag: &str) -> Env {
            let d = std::env::temp_dir().join(format!("vmws-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Env { d }
        }
        /// 每次调用都是「重建的应用状态」：新的草稿目录对象、新的数据库连接
        fn store(&self) -> DraftStore {
            DraftStore::new(self.d.join(".autosave"))
        }
        fn conn(&self) -> Connection {
            crate::db::open(&self.d.join("library.db")).unwrap()
        }
        fn a_path(&self) -> PathBuf {
            self.d.join("工程 A.vmproj")
        }
        /// 工程目录下全部文件（相对路径 + 内容摘要），数据库文件除外
        fn files(&self) -> Vec<(String, String)> {
            let mut v = Vec::new();
            let mut stack = vec![self.d.clone()];
            while let Some(x) = stack.pop() {
                for e in std::fs::read_dir(&x).unwrap().flatten() {
                    let p = e.path();
                    let rel = p.strip_prefix(&self.d).unwrap().to_string_lossy().to_string();
                    if rel.starts_with("library.db") {
                        continue;
                    }
                    if p.is_dir() {
                        stack.push(p);
                    } else {
                        v.push((rel, sha(&std::fs::read(&p).unwrap())));
                    }
                }
            }
            v.sort();
            v
        }
    }

    fn edit(slot: &mut Slot, store: &DraftStore, e: Edit) {
        slot.ensure_writable().unwrap();
        let r = slot.session.revision();
        slot.session.apply(r, &e).unwrap();
        slot.dirty = true;
        autosave(store, slot).unwrap();
    }

    /// 保存工程 A；会话一编辑成 B 后崩溃；会话二打开 A（B 归档）选稍后处理，编辑成 C、自动保存后崩溃。
    /// 返回 (A, B, C, B 的待恢复键)。
    fn crash_with_b_pending_and_c_on_disk(env: &Env) -> (ProjectV1, ProjectV1, ProjectV1, String) {
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        {
            let (store, conn) = (env.store(), env.conn());
            let mut s = Slot::new(EditSession::new(a.clone()), None, true);
            save(&store, &conn, &mut s, &env.a_path(), 1).unwrap();
        }
        let b = {
            let store = env.store();
            let mut s = open_file(&store, &env.a_path()).unwrap();
            assert!(s.recovery.is_none());
            edit(&mut s, &store, Edit::Remove { segment_id: "seg-2".into() });
            edit(&mut s, &store, Edit::Move { segment_id: "seg-3".into(), to_index: 0 });
            s.session.project().clone()
        }; // 崩溃：未保存，会话草稿 B 留在磁盘
        let (c, kb) = {
            let store = env.store();
            let mut s = open_file(&store, &env.a_path()).unwrap();
            let kb = s.recovery.as_ref().unwrap().key.clone();
            assert!(!kb.is_empty());
            assert_eq!(store.load_pending(&kb).unwrap(), b);
            resolve_recovery(&store, &mut s, "later", None).unwrap();
            edit(&mut s, &store, Edit::SetRange { segment_id: "seg-1".into(), in_pts: 450000, out_pts: 900000 });
            edit(&mut s, &store, Edit::Remove { segment_id: "seg-3".into() });
            (s.session.project().clone(), kb)
        }; // 崩溃：会话草稿 C 留在磁盘，尚未归档
        assert!(a != b && b != c && a != c);
        (a, b, c, kb)
    }

    fn pending_with(store: &DraftStore, p: &ProjectV1) -> Vec<String> {
        store.list_pending().into_iter().filter(|x| store.load_pending(&x.key).ok().as_ref() == Some(p)).map(|x| x.key).collect()
    }

    #[test]
    fn u1_restart_pick_older_directly_keeps_newer_session() {
        let env = Env::new("u1direct");
        let (a, b, c, kb) = crash_with_b_pending_and_c_on_disk(&env);
        let a_file = sha(&std::fs::read(env.a_path()).unwrap());
        // 重启：不先打开 A，直接在恢复列表选 B
        let (store, conn) = (env.store(), env.conn());
        let mut s = reopen_pending(&store, &conn, &kb).unwrap();
        assert_eq!(*s.session.project(), a, "基准是已保存的 A");
        assert_eq!(s.recovery.as_ref().unwrap().key, kb);
        assert_eq!(s.protected.len(), 1, "磁盘上的 C 在打开前已保全");
        assert!(!store.session_path(&a.id).exists());
        let rv = s.session.revision();
        resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
        assert_eq!(*s.session.project(), b);
        // 磁盘：会话草稿 = B；C 仍可恢复；A 文件未变
        assert_eq!(store.read_session(&a.id).unwrap().0, b);
        assert_eq!(pending_with(&store, &c).len(), 1, "C 恰好一份");
        assert!(pending_with(&store, &b).is_empty(), "B 已被消费");
        assert_eq!(sha(&std::fs::read(env.a_path()).unwrap()), a_file);
        // 再重启：C 仍在列表，片段边界与顺序一致
        let s3 = env.store();
        let kc = pending_with(&s3, &c);
        let back = s3.load_pending(&kc[0]).unwrap();
        assert_eq!(
            back.timeline.iter().map(|x| (&x.id, x.in_pts, x.out_pts)).collect::<Vec<_>>(),
            c.timeline.iter().map(|x| (&x.id, x.in_pts, x.out_pts)).collect::<Vec<_>>()
        );
        // 重复点击：第二次无操作，不改文件
        let before = env.files();
        let rv = s.session.revision();
        resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
        assert_eq!(env.files(), before);
        assert!(reopen_pending(&env.store(), &conn, &kb).is_err(), "已消费的键不能再进入");
    }

    #[test]
    fn u1_open_a_first_then_pick_b_and_restore_c_first() {
        // 先开 A 再选 B
        let env = Env::new("u1openfirst");
        let (a, b, c, kb) = crash_with_b_pending_and_c_on_disk(&env);
        let (store, _conn) = (env.store(), env.conn());
        let mut s = open_file(&store, &env.a_path()).unwrap();
        let kc = s.recovery.as_ref().unwrap().key.clone();
        assert_eq!(store.load_pending(&kc).unwrap(), c, "打开 A 时 C 被归档并提示");
        resolve_recovery(&store, &mut s, "later", None).unwrap();
        // 已打开时从列表进入 B：只换提示（命令层），这里直接设置同样的提示
        s.recovery = Some(pending_recovery(&store.find_pending(&kb).unwrap(), None));
        resolve_recovery(&store, &mut s, "restore", None).unwrap();
        assert_eq!(*s.session.project(), b);
        assert_eq!(pending_with(&store, &c).len(), 1);
        assert_eq!(*s.session.project() != a, true);

        // 另一入口对照：先恢复 C，B 仍在列表
        let env = Env::new("u1cfirst");
        let (_a, b, c, kb) = crash_with_b_pending_and_c_on_disk(&env);
        let (store, _conn) = (env.store(), env.conn());
        let mut s = open_file(&store, &env.a_path()).unwrap();
        resolve_recovery(&store, &mut s, "restore", None).unwrap();
        assert_eq!(*s.session.project(), c);
        assert_eq!(store.load_pending(&kb).unwrap(), b);
    }

    #[test]
    fn u1_unsaved_project_same_mtime_and_write_failure() {
        // 从未保存过的工程：基准是 B 本身；磁盘会话 C 时间戳与 B 相同也要保全（不看时间）
        let env = Env::new("u1unsaved");
        let store = env.store();
        let conn = env.conn();
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let mut s = Slot::new(EditSession::new(a.clone()), None, true);
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-1".into() });
        let b = s.session.project().clone();
        let kb = store.archive_session(&a.id, "autosave").unwrap().unwrap().key;
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-2".into() });
        let c = s.session.project().clone();
        drop(s);
        let t = std::fs::metadata(&store.find_pending(&kb).unwrap().path).unwrap().modified().unwrap();
        std::fs::File::options().write(true).open(store.session_path(&a.id)).unwrap().set_modified(t).unwrap();
        let st2 = env.store();
        let mut s = reopen_pending(&st2, &conn, &kb).unwrap();
        assert!(s.path.is_none());
        assert_eq!(*s.session.project(), b);
        assert_eq!(pending_with(&st2, &c).len(), 1);
        // 保存中断：写会话失败 → 文件与内存都不变，B、C 都还在
        let mut failing = env.store();
        failing.fail_session_write = true;
        let before = env.files();
        let rev = s.session.revision();
        assert!(matches!(resolve_recovery(&failing, &mut s, "restore", Some(rev)), Err(RecoveryError::Io(_))));
        assert_eq!(env.files(), before);
        assert_eq!(*s.session.project(), b);
        assert!(s.recovery.is_some());
        // 重试成功，不产生重复副本
        resolve_recovery(&st2, &mut s, "restore", Some(rev)).unwrap();
        assert_eq!(pending_with(&st2, &c).len(), 1);
        assert_eq!(st2.read_session(&a.id).unwrap().0, b);
    }

    #[test]
    fn u1_memory_edit_d_and_disk_c_both_kept() {
        // 打开 B 的提示后又编辑出 D，同时磁盘上另有 C（例如另一个实例写的）：恢复时 C、D 都保全，且不重复
        let env = Env::new("u1d");
        let (a, b, c, kb) = crash_with_b_pending_and_c_on_disk(&env);
        let (store, conn) = (env.store(), env.conn());
        let mut s = reopen_pending(&store, &conn, &kb).unwrap();
        // 用户先编辑 D（自动保存写会话草稿 D）
        edit(&mut s, &store, Edit::SetRange { segment_id: "seg-2".into(), in_pts: 900000, out_pts: 1350000 });
        let dd = s.session.project().clone();
        // 外部又写入 C 到会话位置（模拟另一个进程）
        store.write_session(&c).unwrap();
        let rv = s.session.revision();
        resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
        assert_eq!(*s.session.project(), b);
        assert_eq!(pending_with(&store, &c).len(), 1, "C 只有一份（打开时保全的那份，按内容去重）");
        assert_eq!(pending_with(&store, &dd).len(), 1, "D 另存一份");
        assert!(a != dd);
    }

    #[test]
    fn u2_archive_failure_blocks_every_write_path() {
        let env = Env::new("u2");
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let conn = env.conn();
        {
            let store = env.store();
            let mut s = Slot::new(EditSession::new(a.clone()), None, true);
            save(&store, &conn, &mut s, &env.a_path(), 1).unwrap();
            edit(&mut s, &store, Edit::Remove { segment_id: "seg-2".into() });
        } // 崩溃，会话草稿 C 在磁盘
        let c = env.store().read_session(&a.id).unwrap().0;
        let mut failing = env.store();
        failing.fail_archive = true; // 归档目录写不了；会话目录与原工程可写
        let mut s = open_file(&failing, &env.a_path()).unwrap();
        assert!(matches!(s.read_only, Some(ReadOnly::ArchiveFailed(_))));
        let before = env.files();
        let projects = |c: &Connection| c.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get::<_, i64>(0)).unwrap();
        let n0 = projects(&conn);
        // 编辑、撤销、保存（原路径 / 同 ID 另一路径）、自动保存、恢复：都被拒绝，文件不变
        assert!(s.ensure_writable().is_err());
        assert!(save(&failing, &conn, &mut s, &env.a_path(), 2).is_err());
        assert!(save(&failing, &conn, &mut s, &env.d.join("别名.vmproj"), 2).is_err());
        autosave(&failing, &mut s).unwrap();
        assert!(matches!(resolve_recovery(&failing, &mut s, "restore", None), Err(RecoveryError::ReadOnly(_))));
        assert!(matches!(resolve_recovery(&failing, &mut s, "retry_archive", None), Err(RecoveryError::Io(_))));
        assert_eq!(env.files(), before);
        assert_eq!(projects(&conn), n0);
        assert!(s.read_only.is_some(), "失败与取消不解除只读");
        // 另存为新工程：新 ID、新路径，原件与原只读状态不变
        let mut copy = save_as_copy(&s, "p-copy", "副本");
        save(&failing, &conn, &mut copy, &env.d.join("副本.vmproj"), 3).unwrap();
        assert!(s.read_only.is_some());
        assert_eq!(failing.read_session(&a.id).unwrap().0, c);
        assert_eq!(saved_path(&conn, &a.id).unwrap(), env.a_path());
        // 修复权限后重试归档 → 解除只读，C 进入恢复列表，正常编辑保存
        let store = env.store();
        resolve_recovery(&store, &mut s, "retry_archive", None).unwrap();
        assert!(s.read_only.is_none());
        let k = s.recovery.as_ref().unwrap().key.clone();
        assert_eq!(store.load_pending(&k).unwrap(), c);
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-3".into() });
        save(&store, &conn, &mut s, &env.a_path(), 4).unwrap();
    }

    #[test]
    fn u2_newer_version_and_writable_control() {
        let env = Env::new("u2newer");
        let mut v: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
        v["version"] = serde_json::json!(99);
        let f = env.d.join("新版.vmproj");
        std::fs::write(&f, v.to_string()).unwrap();
        let before = env.files();
        assert!(matches!(open_file(&env.store(), &f), Err(OpenError::Newer(99))));
        assert_eq!(env.files(), before);
        // 普通可写对照
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let (store, conn) = (env.store(), env.conn());
        let mut s = Slot::new(EditSession::new(a), None, true);
        save(&store, &conn, &mut s, &env.a_path(), 1).unwrap();
        let mut s = open_file(&store, &env.a_path()).unwrap();
        assert!(s.read_only.is_none());
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-1".into() });
        save(&store, &conn, &mut s, &env.a_path(), 2).unwrap();
        assert!(!store.session_path(&s.session.project().id).exists());
    }

    // ---------------- 审核包 draft-extra.rs / flow-extra.rs 原样并入（第六轮 V1 与正常闭环对照）
    // Insert inside crates/library/src/workspace.rs::tests, before its closing brace.
    // Real temp project + DB + autosave. No UI or production project is accessed.
    fn review5_saved_path_case(replace_file: bool) {
        let env = Env::new(if replace_file { "r5-other-id" } else { "r5-control" });
        let path = env.a_path();
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let c = {
            let (store, db) = (env.store(), env.conn());
            let mut slot = Slot::new(EditSession::new(a.clone()), None, true);
            save(&store, &db, &mut slot, &path, 1).unwrap();
            edit(&mut slot, &store, Edit::Remove { segment_id: "seg-3".into() });
            slot.session.project().clone()
        }; // crash: C exists on disk, DB still points to A's path
        if replace_file {
            let mut b = a.clone();
            b.id = "review5-independent-b".into();
            b.name = Some("独立工程 B".into());
            crate::drafts::write_atomic(&path, b.to_json_pretty().as_bytes()).unwrap();
            assert_eq!(read_project(&path).unwrap(), b);
        }
        // An older file copied with timestamps preserved: C is listed on startup.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        let (store, db) = (env.store(), env.conn());
        assert!(mtime_ms(&store.session_path(&a.id)) > mtime_ms(&path));
        let before = std::fs::read(&path).unwrap();
        let before_id = read_project(&path).unwrap().id;
        let outcome = match open_session_draft(&store, &db, &a.id) {
            Ok(mut slot) => {
                assert_eq!(slot.session.project(), &c);
                match slot.path.clone() {
                    Some(target) if target == path => save(&store, &db, &mut slot, &target, 2),
                    _ => Err("恢复未绑定到原路径".to_string()),
                }
            }
            Err(e) => Err(format!("恢复被拒绝: {e:?}")),
        };
        let after = read_project(&path).unwrap();
        if !replace_file {
            outcome.expect("同 ID 对照应允许保存");
            assert_eq!(after, c);
            return;
        }
        let intact = std::fs::read(&path).unwrap() == before;
        let kept = store.read_session(&a.id).is_some_and(|(p, _)| p == c) || !pending_with(&store, &c).is_empty();
        assert!(intact && kept,
            "恢复 A 的 C 草稿不可静默覆盖不同 ID 的 B，且 C 必须可找回。保存结果={outcome:?}, 原目标ID={before_id}, 实际ID={}, 目标原字节保留={intact}, 草稿可找回={kept}",
            after.id);
    }

    #[test]
    fn review5_same_id_restored_draft_can_save() {
        review5_saved_path_case(false);
    }

    #[test]
    fn review5_different_id_at_saved_path_must_not_be_overwritten() {
        review5_saved_path_case(true);
    }

    #[test]
    fn review5_replace_undo_redo_save_reopen() {
        let env = Env::new("r5-replace-roundtrip");
        let path = env.a_path();
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let mut new_source = a.media[0].clone();
        new_source.id = "r5-replacement".to_string();
        new_source.path = "alternate-source.mp4".to_string();
        let batch = Edit::Batch {
            edits: vec![
                Edit::AddMedia { media: new_source.clone() },
                Edit::Replace {
                    segment_id: a.timeline[0].id.clone(),
                    media_id: new_source.id.clone(),
                    in_pts: new_source.start_pts,
                    out_pts: new_source.end_pts(),
                },
            ],
        };
        let expected = {
            let store = env.store();
            let db = env.conn();
            let mut s = Slot::new(EditSession::new(a.clone()), None, true);
            save(&store, &db, &mut s, &path, 1).unwrap();
            edit(&mut s, &store, batch.clone());
            let replaced = s.session.project().clone();
            assert_eq!(replaced.timeline.len(), a.timeline.len());
            assert_eq!(replaced.timeline[0].media_id, new_source.id);
            s.session.undo(s.session.revision()).unwrap();
            autosave(&store, &mut s).unwrap();
            assert_eq!(s.session.project(), &a);
            s.session.redo(s.session.revision()).unwrap();
            autosave(&store, &mut s).unwrap();
            assert_eq!(s.session.project(), &replaced);
            save(&store, &db, &mut s, &path, 2).unwrap();
            replaced
        };
        let restored = open_file(&env.store(), &path).unwrap();
        assert_eq!(restored.session.project(), &expected);
        let mut locked = a.clone();
        locked.timeline[0].locked = true;
        let mut s = EditSession::new(locked.clone());
        assert!(s.apply(s.revision(), &batch).is_err());
        assert_eq!(s.project(), &locked);
    }

    // ---------------- 第六轮 V1：保存服务只覆盖「打开或上次保存时的那一份」
    fn mtime_of(p: &Path) -> std::time::SystemTime {
        std::fs::metadata(p).unwrap().modified().unwrap()
    }

    /// 保存 A，编辑成 C（自动保存），崩溃；返回 (A, C)
    fn crash_with_c(env: &Env) -> (ProjectV1, ProjectV1) {
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let (store, db) = (env.store(), env.conn());
        let mut slot = Slot::new(EditSession::new(a.clone()), None, true);
        save(&store, &db, &mut slot, &env.a_path(), 1).unwrap();
        edit(&mut slot, &store, Edit::Remove { segment_id: "seg-3".into() });
        (a, slot.session.project().clone())
    }

    fn draft_kept(store: &DraftStore, id: &str, c: &ProjectV1) -> bool {
        store.read_session(id).is_some_and(|(p, _)| &p == c) || !pending_with(store, c).is_empty()
    }

    #[test]
    fn v1_restored_draft_never_overwrites_a_changed_target() {
        // 每例：崩溃后改动原路径上的文件，再找回草稿。原字节、映射、草稿、dirty 与重启结果逐项核对
        let cases: &[(&str, fn(&Path, &ProjectV1))] = &[
            ("other_id", |p, a| {
                let mut b = a.clone();
                b.id = "v1-other".into();
                crate::drafts::write_atomic(p, b.to_json_pretty().as_bytes()).unwrap();
            }),
            ("same_id_external_edit_same_mtime", |p, a| {
                let mt = mtime_of(p);
                let mut b = a.clone();
                b.name = Some("外部改过".into());
                crate::drafts::write_atomic(p, b.to_json_pretty().as_bytes()).unwrap();
                std::fs::File::options().write(true).open(p).unwrap().set_modified(mt).unwrap();
            }),
            ("bad_json", |p, _| std::fs::write(p, b"{ not json").unwrap()),
            ("newer_version", |p, a| {
                let mut v: serde_json::Value = serde_json::from_str(&a.to_json_pretty()).unwrap();
                v["version"] = serde_json::json!(99);
                std::fs::write(p, v.to_string()).unwrap();
            }),
            ("missing", |p, _| std::fs::remove_file(p).unwrap()),
        ];
        for (name, mutate) in cases {
            let env = Env::new(&format!("v1-{name}"));
            let path = env.a_path();
            let (a, c) = crash_with_c(&env);
            mutate(&path, &a);
            let before = std::fs::read(&path).ok();
            let mapped =
                || env.conn().query_row("SELECT path FROM projects WHERE id=?1", params![a.id], |r| r.get::<_, String>(0)).unwrap();
            let map_before = mapped();
            let (store, db) = (env.store(), env.conn());
            let mut slot = open_session_draft(&store, &db, &a.id).unwrap();
            assert_eq!(slot.session.project(), &c, "{name}");
            assert!(slot.conflict.is_some() && slot.path.is_none(), "{name}：应识别冲突、不绑定原路径");
            // 任何保存到原路径的尝试都被拒绝
            let r = save_detailed(&store, &db, &mut slot, &path, 2);
            assert!(matches!(r, Err(SaveError::Conflict(_))), "{name}: {r:?}");
            assert_eq!(std::fs::read(&path).ok(), before, "{name}：原字节不变");
            assert_eq!(mapped(), map_before, "{name}：projects 映射不变");
            assert!(draft_kept(&store, &a.id, &c), "{name}：草稿可找回");
            assert!(slot.dirty, "{name}：仍是未保存");
            // 重启：仍是冲突、草稿仍在
            let again = open_session_draft(&env.store(), &env.conn(), &a.id).unwrap();
            assert!(again.conflict.is_some(), "{name}");
            // 另存为新工程：成功，原文件不变，新工程可重开
            let mut copy = save_as_copy(&slot, "v1-copy", "副本");
            let np = env.d.join("副本.vmproj");
            save(&store, &db, &mut copy, &np, 3).unwrap();
            assert_eq!(std::fs::read(&path).ok(), before, "{name}");
            let re = open_file(&env.store(), &np).unwrap();
            assert_eq!(re.session.project().timeline, c.timeline);
        }
    }

    #[test]
    fn v1_target_replaced_after_restore_and_same_name_save_as() {
        let env = Env::new("v1-after");
        let path = env.a_path();
        let (a, c) = crash_with_c(&env);
        let (store, db) = (env.store(), env.conn());
        let mut slot = open_session_draft(&store, &db, &a.id).unwrap();
        assert!(slot.conflict.is_none() && slot.path.as_deref() == Some(path.as_path()), "同一份文件：正常绑定");
        // 恢复之后、保存之前原路径被换成另一个工程
        let mut b = a.clone();
        b.id = "v1-b".into();
        crate::drafts::write_atomic(&path, b.to_json_pretty().as_bytes()).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(save_detailed(&store, &db, &mut slot, &path, 2), Err(SaveError::Conflict(_))));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(draft_kept(&store, &a.id, &c) && slot.dirty);
        // 同名另存（目标已有文件）→ 不覆盖
        let other = env.d.join("已有.vmproj");
        std::fs::write(&other, b"keep").unwrap();
        let mut copy = save_as_copy(&slot, "v1-c2", "已有");
        assert!(matches!(save_detailed(&store, &db, &mut copy, &other, 3), Err(SaveError::Exists(_))));
        assert_eq!(std::fs::read(&other).unwrap(), b"keep");
    }

    #[test]
    fn v1_write_or_register_failure_restores_file_and_retry_succeeds() {
        let env = Env::new("v1-fail");
        let path = env.a_path();
        let (a, c) = crash_with_c(&env);
        let (store, db) = (env.store(), env.conn());
        let mut slot = open_session_draft(&store, &db, &a.id).unwrap();
        let before = std::fs::read(&path).unwrap();
        // 文件写好后登记失败（注入）
        FAIL_AFTER_WRITE.with(|f| f.set(true));
        let r = save_detailed(&store, &db, &mut slot, &path, 2);
        FAIL_AFTER_WRITE.with(|f| f.set(false));
        assert!(matches!(r, Err(SaveError::Db(_))), "{r:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before, "失败后原文件恢复");
        assert!(slot.dirty && draft_kept(&store, &a.id, &c));
        // 数据库触发器让登记失败
        db.execute_batch("CREATE TEMP TRIGGER v1_db BEFORE UPDATE ON projects BEGIN SELECT RAISE(ABORT, 'v1_db'); END;").unwrap();
        assert!(matches!(save_detailed(&store, &db, &mut slot, &path, 3), Err(SaveError::Db(_))));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        db.execute_batch("DROP TRIGGER v1_db").unwrap();
        // 解除后重试：成功、草稿清理、重启后读到 C
        save(&store, &db, &mut slot, &path, 4).unwrap();
        assert!(!slot.dirty);
        assert!(env.store().read_session(&a.id).is_none());
        assert_eq!(open_file(&env.store(), &path).unwrap().session.project(), &c);
        // 覆盖前的旧文件留有备份
        assert!(std::fs::read_dir(env.store().root.join("replaced"))
            .unwrap()
            .flatten()
            .any(|e| std::fs::read(e.path()).unwrap() == before));
    }

    #[test]
    fn v1_concurrent_saves_only_one_wins() {
        let env = Env::new("v1-conc");
        let path = env.a_path();
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        {
            let mut s = Slot::new(EditSession::new(a.clone()), None, true);
            save(&env.store(), &env.conn(), &mut s, &path, 1).unwrap();
        }
        let mk = |seg: &'static str| {
            let store = env.store();
            let mut s = open_file(&store, &path).unwrap();
            let r = s.session.revision();
            s.session.apply(r, &Edit::Remove { segment_id: seg.into() }).unwrap();
            s.dirty = true;
            s
        };
        let (s1, s2) = (mk("seg-2"), mk("seg-3"));
        let d = env.d.clone();
        let p2 = path.clone();
        let hs: Vec<_> = [s1, s2]
            .into_iter()
            .enumerate()
            .map(|(i, mut s)| {
                let d = d.clone();
                let p = p2.clone();
                std::thread::spawn(move || {
                    let store = DraftStore::new(d.join(".autosave"));
                    let db = crate::db::open(&d.join("library.db")).unwrap();
                    save_detailed(&store, &db, &mut s, &p, 10 + i as i64).is_ok()
                })
            })
            .collect();
        let oks = hs.into_iter().map(|h| h.join().unwrap()).filter(|x| *x).count();
        assert_eq!(oks, 1, "同一基准的两次保存只能成功一次，另一方得到冲突");
        let on_disk = open_file(&env.store(), &path).unwrap();
        assert_eq!(on_disk.session.project().timeline.len(), 2);
    }

    #[test]
    fn v1_second_save_with_noncanonical_new_path() {
        // Windows CI 暴露：首次保存时目标不存在，规范化得到短名写法；文件建好后再规范化是长名写法，
        // 第二次保存被误判为「新目标已存在」。这里用含 .. 的写法在 Linux 上复现同一类差异
        let env = Env::new("v1-noncanon");
        std::fs::create_dir_all(env.d.join("sub")).unwrap();
        let p = env.d.join("sub").join("..").join("工程 A.vmproj");
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let (store, db) = (env.store(), env.conn());
        let mut s = Slot::new(EditSession::new(a), None, true);
        save(&store, &db, &mut s, &p, 1).unwrap();
        let r = s.session.revision();
        s.session.apply(r, &Edit::Remove { segment_id: "seg-3".into() }).unwrap();
        s.dirty = true;
        save(&store, &db, &mut s, &p, 2).expect("同一文件第二次保存应成功");
        assert_eq!(open_file(&env.store(), &env.a_path()).unwrap().session.project().timeline.len(), 2);
    }
}
