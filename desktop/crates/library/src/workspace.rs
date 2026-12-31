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

use crate::drafts::{sha, DraftBase, DraftProbe, DraftStore, Pending};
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
    /// 第七轮 W1：这份草稿的来源与当前打开的磁盘工程对不上（磁盘工程在草稿之后被修改、草稿没有可靠来源等）。
    /// 为空表示来源可靠，恢复后可以照常保存回原位置；不为空时恢复后只能查看、编辑、另存。
    #[serde(default)]
    pub source_conflict: Option<String>,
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
    /// 第七轮 W3：上次保存登记失败且文件没能还原（目标此刻是这次写出的新内容）。再次保存前先重试还原；
    /// 期间停止自动清理备份。界面据此提示「登记失败，文件未还原」。
    pub unrestored: Option<SaveJournal>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Baseline {
    pub path: PathBuf,
    pub project_id: String,
    pub sha: String,
    pub ident: Option<vm_core::SourceIdent>,
}

impl Baseline {
    /// 作为草稿来源持久化
    pub fn as_draft_base(&self) -> DraftBase {
        DraftBase { path: self.path.to_string_lossy().to_string(), sha: self.sha.clone(), ident: self.ident.clone() }
    }
}

/// 两个写法可能不同的路径是不是同一个目标：规范路径相同，或磁盘上是同一个文件（卷号 + 文件号）。
/// 第六轮 Windows 短名/长名教训：不能只比较路径字符串。
fn same_target(rec_path: &Path, rec_ident: Option<&vm_core::SourceIdent>, target: &Path) -> bool {
    canon(rec_path) == canon(target)
        || (target.exists()
            && matches!((rec_ident, crate::identity::capture(target)), (Some(x), Some(y))
                if x.volume_id.is_some() && x.file_id.is_some() && x.volume_id == y.volume_id && x.file_id == y.file_id))
}

/// 第七轮 W1 统一来源核对：草稿 `base` 能否证明自己基于 `target` 上此刻的这一份工程（同一工程 ID、同一目标、内容摘要一致）。
/// 普通打开后恢复、待恢复列表重开后恢复、工程已在内存时恢复、直接找回会话草稿都走这里。
/// 成功返回此刻读到的基准（同一次读取的字节）；失败返回原因——绝不把打开时看到的新内容追认为旧草稿的来源。
pub fn verify_draft_base(base: Option<&DraftBase>, target: &Path, project_id: &str) -> Result<Baseline, String> {
    if !target.is_file() {
        return Err("原路径上的工程文件不在了（可能已移动、删除或换了盘）".to_string());
    }
    let (fp, cur) = match read_with_baseline(target) {
        Ok(x) => x,
        Err(OpenError::Newer(v)) => return Err(format!("原路径上的工程由更新的程序写入（格式 {v}）")),
        Err(OpenError::Invalid(m)) | Err(OpenError::Io(m)) => return Err(format!("原路径上的工程读不了（{m}）")),
    };
    if fp.id != project_id {
        return Err(format!("原路径上的文件已是另一个工程（{}）", fp.id));
    }
    let Some(b) = base else {
        return Err("无法确认草稿基于原路径上的哪一份文件（草稿没有可靠的来源记录）".to_string());
    };
    if !same_target(Path::new(&b.path), b.ident.as_ref(), target) {
        return Err("草稿基于另一个位置的工程文件".to_string());
    }
    if b.sha != cur.sha {
        return Err("原路径上的工程在草稿之后被修改或替换过".to_string());
    }
    Ok(cur)
}

/// 会话当前可能覆盖的目标（基准路径，没有基准时用打开路径）
fn slot_target(slot: &Slot) -> Option<PathBuf> {
    slot.baseline.as_ref().map(|b| b.path.clone()).or_else(|| slot.path.clone())
}

/// 待恢复副本 `pd` 恢复到 `slot` 时能否写回原位置：Ok(Some(基准)) 可以；Ok(None) 会话没有原位置（从未保存），
/// 恢复后保存总是新建文件；Err(原因) 冲突，恢复后只能查看、编辑、另存。
fn restore_verdict(slot: &Slot, pd: &Pending) -> Result<Option<Baseline>, String> {
    if let Some(c) = &slot.conflict {
        return Err(c.clone());
    }
    match slot_target(slot) {
        None => Ok(None),
        Some(t) => verify_draft_base(pd.base.as_ref(), &t, &slot.session.project().id).map(Some),
    }
}

fn conflict_text(why: &str) -> String {
    format!("{why}。为免覆盖，这份草稿不会保存回原位置；可以查看、继续编辑或另存为新工程，原工程与草稿都保留")
}

/// 给会话上的恢复提示补上来源核对结果（只读，不改文件）。打开、重开、重试归档、工程已在内存时进入都调用。
pub fn annotate_recovery(store: &DraftStore, slot: &mut Slot) {
    let Some(rec) = slot.recovery.clone() else { return };
    if rec.key.is_empty() {
        return;
    }
    let note = match store.find_pending(&rec.key) {
        Some(pd) => restore_verdict(slot, &pd).err().map(|w| format!("磁盘上的工程与这份草稿的来源对不上：{w}")),
        None => None,
    };
    if let Some(r) = slot.recovery.as_mut() {
        r.source_conflict = note;
    }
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
            unrestored: None,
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
                    source_conflict: None,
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
                    source_conflict: None,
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
    note_journal(store, &mut slot);
    annotate_recovery(store, &mut slot);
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
        Some(f) => match read_with_baseline(f) {
            Err(e) => {
                // 第七轮 W1：原位置上的工程读不了（坏 JSON、新格式、读取失败）——草稿仍要能进入：以草稿本身打开、不绑定原位置
                let why = match e {
                    OpenError::Newer(v) => format!("原路径上的工程由更新的程序写入（格式 {v}）"),
                    OpenError::Invalid(m) | OpenError::Io(m) => format!("原路径上的工程读不了（{m}）"),
                };
                let p = store.load_pending(key).map_err(OpenError::Io)?;
                let mut s = Slot::new(EditSession::new(p), None, true);
                s.conflict = Some(conflict_text(&why));
                s
            }
            Ok((p, base)) => {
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
        },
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
    note_journal(store, &mut slot);
    annotate_recovery(store, &mut slot);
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
        source_conflict: None,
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
                annotate_recovery(store, slot);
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
            // 第七轮 W1：先核对这份草稿自己的来源能否证明基于此刻原位置上的那一份；不能 → 冲突恢复（只能另存，副本保留）
            let pd = store.find_pending(&rec.key).ok_or_else(|| RecoveryError::Io("找不到这份草稿（可能已经恢复或放弃）".into()))?;
            let verdict = restore_verdict(slot, &pd);
            let cur_base = slot.baseline.as_ref().map(Baseline::as_draft_base);
            let r = store
                .restore_pending_ext(&slot.session, er, protect, &rec.key, slot.autosave_sha.as_deref(), cur_base.as_ref(), verdict.is_ok())
                .map_err(|e| match e {
                    crate::drafts::RestoreError::Stale => RecoveryError::Stale,
                    crate::drafts::RestoreError::Io(m) => RecoveryError::Io(m),
                })?;
            slot.session = EditSession::new(r.project);
            slot.dirty = true;
            match verdict {
                Ok(b) => {
                    if b.is_some() {
                        slot.baseline = b;
                    }
                }
                Err(why) => {
                    slot.baseline = None;
                    slot.conflict = Some(conflict_text(&why));
                }
            }
            // 新会话草稿的来源 = 恢复后这份内容可以覆盖的基准（冲突时为空：崩溃后直接找回也会判为冲突）
            store.write_session_base(&id, &r.session_sha, slot.baseline.as_ref().map(Baseline::as_draft_base).as_ref());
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
    store.write_session_base(&slot.session.project().id, &h, slot.baseline.as_ref().map(Baseline::as_draft_base).as_ref());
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
    // 第七轮 W1：与其他恢复入口同一个核对函数
    match verify_draft_base(store.session_base_for(id, &draft_sha).as_ref(), &rec, id) {
        Ok(base) => {
            slot.path = Some(rec);
            slot.baseline = Some(base);
        }
        Err(why) => slot.conflict = Some(conflict_text(&why)),
    }
    note_journal(store, &mut slot);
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
    /// 登记失败，工程文件已核实恢复原状
    Db(String),
    /// 第七轮 W3：登记失败，而且文件没能还原（读回核对不一致、被占用、被再次替换）。消息说明真实状态与备份位置
    RollbackFailed(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::ReadOnly(m) | SaveError::Conflict(m) | SaveError::Exists(m) | SaveError::Db(m) | SaveError::RollbackFailed(m) => {
                write!(f, "{m}")
            }
            SaveError::Io(e) => write!(f, "保存失败（草稿仍保留）：{e}"),
        }
    }
}

static SAVE_TARGETS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
static SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
    /// 测试注入（仅当前线程）：回滚时 rename/remove 失败（模拟文件被占用、权限变化）
    pub static FAIL_ROLLBACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// 测试注入（仅当前线程）：替换完成后、登记之前调用（模拟外部程序再次改写目标）
    pub static AFTER_REPLACE: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

/// 第七轮 W3：一次保存的分阶段记录（持久化在 `<草稿目录>/save-journal/`），文件替换与数据库登记分开记阶段。
/// 阶段：prepared（临时文件已写）→ backed_up（回滚副本与长期备份已核实）→ replaced/created（目标已是新内容）
/// → 成功后删除记录；登记失败且还原未核实 → rollback_failed（保留记录、回滚副本与备份，停止自动清理）。
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct SaveJournal {
    pub project_id: String,
    pub target: String,
    /// 覆盖前的内容摘要（新建文件时为空）
    pub old_sha: Option<String>,
    pub new_sha: String,
    /// 目标卷上的回滚副本（与目标同目录，可原子改名回去）
    pub rollback: Option<String>,
    /// 长期备份（草稿目录 replaced/，可能在另一卷，已校验摘要）
    pub backup: Option<String>,
    pub stage: String,
    /// 最近一次失败原因
    pub error: Option<String>,
}

fn journal_dir(store: &DraftStore) -> PathBuf {
    store.root.join("save-journal")
}
fn journal_path(store: &DraftStore, target: &Path) -> PathBuf {
    journal_dir(store).join(format!("{}.json", &sha(canon(target).to_string_lossy().as_bytes())[..24]))
}
fn write_journal(store: &DraftStore, j: &SaveJournal) {
    let _ = crate::drafts::write_atomic(
        &journal_path(store, Path::new(&j.target)),
        serde_json::to_vec_pretty(j).unwrap_or_default().as_slice(),
    );
}
/// 这个目标上未完成的保存记录（崩溃或回滚失败留下的）
pub fn read_journal(store: &DraftStore, target: &Path) -> Option<SaveJournal> {
    serde_json::from_slice(&std::fs::read(journal_path(store, target)).ok()?).ok()
}
fn remove_journal(store: &DraftStore, target: &Path) {
    let _ = std::fs::remove_file(journal_path(store, target));
}

/// 打开时检查目标上有没有未完成的保存记录：只提示、不自动删除回滚副本与备份。
/// 目标仍是旧内容（中断在替换之前）→ 记录作废，清掉与旧内容逐字节相同的回滚副本（长期备份保留）。
fn note_journal(store: &DraftStore, slot: &mut Slot) {
    let Some(t) = slot_target(slot) else { return };
    let Some(mut j) = read_journal(store, &t) else { return };
    let cur = std::fs::read(&t).ok().map(|b| sha(&b));
    if cur.is_some() && cur == j.old_sha {
        if let Some(rb) = &j.rollback {
            if std::fs::read(rb).ok().map(|b| sha(&b)) == j.old_sha {
                let _ = std::fs::remove_file(rb);
            }
        }
        remove_journal(store, &t);
        return;
    }
    let msg = format!(
        "上次保存没有完成（{}）：磁盘上的工程{}；原版本备份在「{}」，草稿仍保留。可以查看、重试保存或另存为新工程",
        j.error.clone().unwrap_or_else(|| "程序在登记前退出".into()),
        if cur.as_deref() == Some(j.new_sha.as_str()) {
            "是那次写出的新内容"
        } else {
            "既不是旧版也不是那次写出的内容"
        },
        j.backup.clone().or(j.rollback.clone()).unwrap_or_default()
    );
    if cur.as_deref() == Some(j.new_sha.as_str()) && j.stage == "rollback_failed" && slot.dirty {
        // 回滚失败后崩溃：会话仍持有那次要保存的内容 → 再次保存时先重试还原
        j.error = Some(msg.clone());
        slot.unrestored = Some(j);
    }
    if slot.recovery.is_none() {
        slot.recovery = Some(Recovery {
            key: String::new(),
            error: Some(msg),
            autosave_path: String::new(),
            autosave_ms: 0,
            file_ms: mtime_ms(&t),
            segments: 0,
            source_conflict: None,
        });
    }
}

/// 回滚一次未登记成功的写入。只有读回核实成功才返回 Ok：
/// - 覆盖：目标必须仍是这次写出的内容（否则是之后出现的外部内容，不碰它）→ 回滚副本原子改名回去 → 读回 == 旧摘要；
/// - 新建：目标仍是这次写出的内容 → 删除 → 核实已不存在。
fn rollback_write(j: &SaveJournal) -> Result<(), String> {
    let target = Path::new(&j.target);
    let cur = match std::fs::read(target) {
        Ok(b) => Some(sha(&b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("目标读不了（{e}）")),
    };
    match &j.old_sha {
        Some(old) => {
            if cur.as_deref() == Some(old.as_str()) {
                return Ok(()); // 已是原内容
            }
            if cur.as_deref() != Some(j.new_sha.as_str()) {
                return Err("目标在保存之后又被其他程序改写，为免覆盖它没有还原".into());
            }
            let rb = j.rollback.as_deref().ok_or("没有回滚副本")?;
            if FAIL_ROLLBACK.with(|f| f.get()) {
                return Err("还原失败：目标被占用（测试注入）".into());
            }
            std::fs::rename(rb, target).map_err(|e| format!("还原失败（{e}）"))?;
            match std::fs::read(target) {
                Ok(b) if sha(&b) == *old => Ok(()),
                _ => Err("还原后读回的内容与原版本不一致".into()),
            }
        }
        None => {
            if cur.is_none() {
                return Ok(());
            }
            if cur.as_deref() != Some(j.new_sha.as_str()) {
                return Err("新建的目标在保存之后又被其他程序改写，没有删除".into());
            }
            if FAIL_ROLLBACK.with(|f| f.get()) {
                return Err("删除新建的文件失败：文件被占用（测试注入）".into());
            }
            std::fs::remove_file(target).map_err(|e| format!("删除新建的文件失败（{e}）"))?;
            if target.exists() {
                return Err("新建的文件仍在".into());
            }
            Ok(())
        }
    }
}

/// 写入工程文件并登记到 projects 表（字符串错误，兼容旧调用）。
pub fn save(store: &DraftStore, conn: &Connection, slot: &mut Slot, target: &Path, now_ms: i64) -> Result<(), String> {
    save_detailed(store, conn, slot, target, now_ms).map_err(|e| e.to_string())
}

/// 第七轮 W2：结构化备份名 `v2~<工程ID十六进制>~<毫秒>~<序号>.vmproj`，放在 `<草稿目录>/replaced/`。
/// 归属按完整工程 ID 精确解析（不再按「ID + 短横线」前缀匹配）；同一毫秒的多次保存靠序号区分、不会互相覆盖。
fn backup_name(id: &str, ms: i64, seq: u64) -> String {
    format!("v2~{}~{ms:013}~{seq:04}.vmproj", hex::encode(id.as_bytes()))
}

/// 解析结构化备份名 → (工程 ID, 毫秒, 序号)。旧格式或无法解析的文件返回 None（无法可靠认领，一律保留）。
pub fn parse_backup_name(name: &str) -> Option<(String, i64, u64)> {
    let rest = name.strip_prefix("v2~")?.strip_suffix(".vmproj")?;
    let mut it = rest.split('~');
    let (h, ms, seq) = (it.next()?, it.next()?, it.next()?);
    if it.next().is_some() || ms.len() != 13 || seq.len() < 4 {
        return None;
    }
    let id = String::from_utf8(hex::decode(h).ok()?).ok()?;
    Some((id, ms.parse().ok()?, seq.parse().ok()?))
}

/// 新建一份备份文件（create_new，不覆盖已有备份），从 `src` 复制并校验摘要
fn make_backup(dir: &Path, id: &str, now_ms: i64, src: &Path, expect_sha: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    loop {
        let seq = SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) % 10_000;
        let p = dir.join(backup_name(id, now_ms, seq));
        let mut out = match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let r = (|| {
            let mut inp = std::fs::File::open(src)?;
            std::io::copy(&mut inp, &mut out)?;
            out.sync_all()?;
            if std::fs::read(&p).map(|b| sha(&b))? != expect_sha {
                return Err(std::io::Error::other("备份读回的内容与原版本不一致"));
            }
            Ok(())
        })();
        return match r {
            Ok(()) => Ok(p),
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(&p);
                Err(e)
            }
        };
    }
}

/// 目标卷上的回滚副本：优先硬链接（保留旧文件本身），不支持时复制；都要核对摘要
fn make_rollback(target: &Path, now_ms: i64, expect_sha: &str) -> std::io::Result<PathBuf> {
    let dir = target.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let name = target.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let seq = SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let rb = dir.join(format!(".{name}.rollback-{}-{now_ms}-{seq}", std::process::id()));
    if std::fs::hard_link(target, &rb).is_err() {
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&rb)?;
        std::io::copy(&mut std::fs::File::open(target)?, &mut out)?;
        out.sync_all()?;
    }
    if std::fs::read(&rb).map(|b| sha(&b))? != expect_sha {
        let _ = std::fs::remove_file(&rb);
        return Err(std::io::Error::other("CHANGED"));
    }
    Ok(rb)
}

/// 统一的保存服务（快捷键、按钮、关闭时保存、另存、各种恢复后的保存都走这里）：
/// 1. 只读拒绝；有冲突（草稿对不上原文件）拒绝保存到任何「同工程」位置以外的覆盖；
/// 2. 上次登记失败、文件未还原 → 先重试还原，核实成功才继续；
/// 3. 目标是基准文件 → 磁盘上必须仍是基准那一份（内容摘要一致）；目标是新位置 → 目标必须不存在；
/// 4. 同一目标串行；临时文件写完 fsync；覆盖前在目标卷做回滚副本、在草稿目录做长期备份（都核对摘要），
///    分阶段记录，最后核对一次再原子替换；新目标用「不覆盖」的方式落盘；
/// 5. 登记数据库失败 → 还原文件并读回核实：成功才报「已恢复原状」，否则报「登记失败，文件未还原」并保留一切；
/// 6. 全部成功后才标记已保存、更新基准、清理本会话写的草稿，最后才清理旧备份（每个工程保留最近 5 份）。
pub fn save_detailed(store: &DraftStore, conn: &Connection, slot: &mut Slot, target: &Path, now_ms: i64) -> Result<(), SaveError> {
    check_save(slot).map_err(SaveError::ReadOnly)?;
    if let Some(c) = &slot.conflict {
        return Err(SaveError::Conflict(c.clone()));
    }
    let tc = canon(target);
    let _lock = lock_target(&tc)?;
    if let Some(j) = slot.unrestored.clone() {
        match rollback_write(&j) {
            Ok(()) => {
                if let Some(rb) = &j.rollback {
                    let _ = std::fs::remove_file(rb);
                }
                remove_journal(store, Path::new(&j.target));
                slot.unrestored = None;
            }
            Err(why) => {
                let mut j2 = j.clone();
                j2.error = Some(why.clone());
                write_journal(store, &j2);
                slot.unrestored = Some(j2);
                return Err(SaveError::RollbackFailed(format!(
                    "上次登记失败后文件仍未还原（{why}）。原版本备份在「{}」，草稿仍保留；可以解除占用后重试，或另存为新工程",
                    j.backup.clone().or(j.rollback.clone()).unwrap_or_default()
                )));
            }
        }
    }
    // 同一个目标：规范路径相同；或（Windows 短名/长名等写法不同）磁盘上就是基准记录的那个文件（卷号 + 文件号）
    let over = slot.baseline.as_ref().filter(|b| b.path == tc || same_target(&b.path, b.ident.as_ref(), target)).cloned();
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
    let new_sha = sha(json.as_bytes());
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
    let mut journal = SaveJournal {
        project_id: p.id.clone(),
        target: target.to_string_lossy().to_string(),
        old_sha: over.as_ref().map(|b| b.sha.clone()),
        new_sha: new_sha.clone(),
        rollback: None,
        backup: None,
        stage: "prepared".into(),
        error: None,
    };
    match &over {
        Some(b) => {
            let fail = |e: SaveError, extra: &[&Path]| {
                let _ = std::fs::remove_file(&tmp);
                for x in extra {
                    let _ = std::fs::remove_file(x);
                }
                e
            };
            // 回滚副本（目标卷）
            let rb = match make_rollback(target, now_ms, &b.sha) {
                Ok(x) => x,
                Err(e) if e.to_string() == "CHANGED" => {
                    return Err(fail(SaveError::Conflict("原工程文件在保存过程中被修改，未保存".into()), &[]))
                }
                Err(e) => return Err(fail(SaveError::Io(e), &[])),
            };
            // 长期备份（草稿目录，可能在另一卷）
            let bk = make_backup(&store.root.join("replaced"), &p.id, now_ms, &rb, &b.sha).map_err(|e| fail(SaveError::Io(e), &[&rb]))?;
            journal.rollback = Some(rb.to_string_lossy().to_string());
            journal.backup = Some(bk.to_string_lossy().to_string());
            journal.stage = "backed_up".into();
            write_journal(store, &journal);
            // 替换前最后核对：仍是基准那一份
            if std::fs::read(target).map(|x| sha(&x)).ok().as_deref() != Some(b.sha.as_str()) {
                remove_journal(store, target);
                return Err(fail(SaveError::Conflict("原工程文件在保存过程中被修改，未保存".into()), &[&rb, &bk]));
            }
            if let Err(e) = std::fs::rename(&tmp, target) {
                remove_journal(store, target);
                return Err(fail(SaveError::Io(e), &[&rb, &bk]));
            }
            journal.stage = "replaced".into();
            write_journal(store, &journal);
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
            journal.stage = "created".into();
            write_journal(store, &journal);
        }
    }
    if let Some(h) = AFTER_REPLACE.with(|f| f.get()) {
        h(target);
    }
    // 登记失败 → 还原并读回核实；核实不了就如实报告，保留回滚副本、备份、草稿与记录，停止自动清理
    let undo_file = |slot: &mut Slot, why: String| -> SaveError {
        match rollback_write(&journal) {
            Ok(()) => {
                remove_journal(store, target);
                SaveError::Db(format!("{why}（工程文件已恢复原状，草稿仍保留）"))
            }
            Err(rb_err) => {
                let mut j = journal.clone();
                j.stage = "rollback_failed".into();
                j.error = Some(format!("{why}；{rb_err}"));
                write_journal(store, &j);
                let keep = j.backup.clone().or(j.rollback.clone()).unwrap_or_default();
                slot.unrestored = Some(j);
                SaveError::RollbackFailed(format!(
                    "{why}；登记失败，文件未还原（{rb_err}）。原版本备份在「{keep}」，草稿仍保留；可以解除占用后重试保存，或另存为新工程"
                ))
            }
        }
    };
    if FAIL_AFTER_WRITE.with(|f| f.get()) {
        return Err(undo_file(slot, "登记失败（测试注入）".into()));
    }
    if let Err(e) = conn.execute(
        "INSERT INTO projects(id, path, name, updated_ms) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET path=excluded.path, name=excluded.name, updated_ms=excluded.updated_ms",
        params![p.id, target.to_string_lossy(), p.name, now_ms],
    ) {
        return Err(undo_file(slot, format!("数据库错误：{e}")));
    }
    // 全部提交成功：清记录与回滚副本，再清旧备份（只清可精确认领、内容有效的本工程备份）
    remove_journal(store, target);
    if let Some(rb) = &journal.rollback {
        let _ = std::fs::remove_file(rb);
    }
    if let Some(bk) = &journal.backup {
        prune_backups(&store.root.join("replaced"), &p.id, Path::new(bk), &journal_backups(store));
    }
    store.clear_session(&p.id, slot.autosave_sha.as_deref());
    slot.path = Some(target.to_path_buf());
    slot.baseline = Some(Baseline { path: canon(target), project_id: p.id.clone(), sha: new_sha, ident: crate::identity::capture(target) });
    slot.dirty = false;
    slot.recovery = None;
    slot.autosave_sha = None;
    Ok(())
}

/// 被覆盖前的旧文件：每个工程只保留最近 5 份。只认结构化名字里精确解析出的同一工程 ID、且内容是该工程的有效工程文件；
/// 旧格式、无法解析、内容损坏或属于别的工程的文件一律不动。按（毫秒, 序号）排序，`keep`（本次备份）永不删除。
/// 其他未完成保存记录（回滚失败、崩溃中断）仍要用的备份：清理时锁定不删
fn journal_backups(store: &DraftStore) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(journal_dir(store)) else { return vec![] };
    rd.flatten()
        .filter_map(|e| serde_json::from_slice::<SaveJournal>(&std::fs::read(e.path()).ok()?).ok())
        .filter_map(|j| j.backup.map(PathBuf::from))
        .collect()
}

fn prune_backups(dir: &Path, id: &str, keep: &Path, locked: &[PathBuf]) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut v: Vec<(i64, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let (owner, ms, seq) = parse_backup_name(&p.file_name()?.to_string_lossy())?;
            if owner != id {
                return None;
            }
            let valid = std::fs::read_to_string(&p).ok().and_then(|t| ProjectV1::from_json(&t).ok()).is_some_and(|x| x.id == id);
            valid.then_some((ms, seq, p))
        })
        .collect();
    v.sort();
    let excess = v.len().saturating_sub(5);
    for (_, _, x) in v.into_iter().take(excess) {
        if x != keep && !locked.contains(&x) {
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

    // ---------------- 第六轮审核包 repro/w6-save.rs、w6-volume.rs、w6-rollback.rs 原样并入（第七轮 W1/W2/W3 修前失败用例，名称保持 review6_ 可追溯）
    // Insert within workspace.rs::tests. Real temporary project, draft and SQLite.
    fn review6_restore_via_archive(restart: bool, external: bool) {
        let env = Env::new(&format!("r6pending-{restart}-{external}"));
        let path = env.a_path();
        let (mut a, c) = crash_with_c(&env);
        let (store, db) = (env.store(), env.conn());
        if external {
            a.name = Some("同 ID，磁盘另有用户修改".into());
            crate::drafts::write_atomic(&path, a.to_json_pretty().as_bytes()).unwrap();
            assert!(open_session_draft(&store, &db, &a.id).unwrap().conflict.is_some(), "直接找回草稿是对照，应该检测出同 ID 外改");
        }
        let original = std::fs::read(&path).unwrap();
        let mut slot = open_file(&store, &path).unwrap();
        if restart {
            let key = slot.recovery.as_ref().unwrap().key.clone();
            resolve_recovery(&store, &mut slot, "later", None).unwrap();
            drop(slot);
            slot = reopen_pending(&env.store(), &env.conn(), &key).unwrap();
        }
        let rv = slot.session.revision();
        resolve_recovery(&store, &mut slot, "restore", Some(rv)).unwrap();
        assert_eq!(slot.session.project(), &c);
        let r = save_detailed(&store, &db, &mut slot, &path, 987);
        let intact = std::fs::read(&path).unwrap() == original;
        if external {
            assert!(
                r.is_err() && intact && draft_kept(&store, &a.id, &c),
                "同 ID 外改后恢复不得默认覆盖，reopen_pending={restart}, save={r:?}, 原文件保留={intact}, 独立草稿保留={}, 冲突={:?}",
                draft_kept(&store, &a.id, &c),
                slot.conflict
            );
        } else {
            assert!(r.is_ok() && read_project(&path).unwrap() == c, "原文件未变的对照应可保存: {r:?}");
        }
    }

    #[test]
    fn review6_archive_control() {
        review6_restore_via_archive(false, false);
    }
    #[test]
    fn review6_open_restore_changed_base() {
        review6_restore_via_archive(false, true);
    }
    #[test]
    fn review6_pending_restore_changed_base() {
        review6_restore_via_archive(true, true);
    }

    #[test]
    fn review6_backup_pruning_isolated_by_project() {
        let env = Env::new("r6backup");
        let (store, db) = (env.store(), env.conn());
        let backups = store.root.join("replaced");
        let mut other_before = Vec::new();
        for (id, count) in [("sample-0", 1), ("sample", 5)] {
            let mut p = ProjectV1::from_json(SAMPLE).unwrap();
            p.id = id.to_string();
            let path = env.d.join(format!("{id}.vmproj"));
            let mut s = Slot::new(EditSession::new(p), None, true);
            save(&store, &db, &mut s, &path, 1_800_000_000_000).unwrap();
            if id == "sample-0" {
                other_before = std::fs::read(&path).unwrap();
            }
            for i in 1..=count {
                if i == 1 {
                    edit(&mut s, &store, Edit::Remove { segment_id: "seg-3".into() });
                }
                save(&store, &db, &mut s, &path, 1_800_000_000_000 + i).unwrap();
            }
            let retained = std::fs::read_dir(&backups).unwrap().flatten().any(|f| std::fs::read(f.path()).unwrap() == other_before);
            assert!(retained, "保存 {id} 后不应清除 sample-0 仅有的一份旧版本");
        }
    }

    #[test]
    #[ignore = "Set VM_REVIEW_VOLUME to a writable temporary directory on a different drive"]
    fn review6_cross_volume_db_rollback() {
        let env = Env::new("review6-volume");
        let dir = std::path::PathBuf::from(std::env::var_os("VM_REVIEW_VOLUME").unwrap()).join(format!(
            "review6-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let (store, db) = (DraftStore::new(dir.clone()), env.conn());
        let path = env.a_path();
        assert_ne!(dir.components().next(), path.components().next(), "two volumes needed");
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        let mut s = Slot::new(EditSession::new(p), None, true);
        save(&store, &db, &mut s, &path, 1).unwrap();
        let before = std::fs::read(&path).unwrap();
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-3".into() });
        db.execute_batch("CREATE TEMP TRIGGER stop_review BEFORE INSERT ON projects BEGIN SELECT RAISE(ABORT,'review6-db-fault'); END;")
            .unwrap();
        let result = save_detailed(&store, &db, &mut s, &path, 2);
        let intact = std::fs::read(&path).unwrap() == before;
        let auto = store.read_session(&s.session.project().id).is_some();
        let backed = std::fs::read_dir(dir.join("replaced"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|b| std::fs::read(b.path()).ok().as_ref() == Some(&before));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(result.is_err() && intact && auto, "跨卷恢复结果={result:?}, 目标原字节保留={intact}, 备份存在={backed}, 草稿存在={auto}");
    }

    #[cfg(windows)]
    #[test]
    fn review6_rollback_locked_target_reports_truth() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::{Duration, Instant};
        let env = Env::new("review6-real-rollback");
        let (store, db) = (env.store(), env.conn());
        let path = env.a_path();
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        let mut s = Slot::new(EditSession::new(p.clone()), None, true);
        save(&store, &db, &mut s, &path, 1).unwrap();
        let before = std::fs::read(&path).unwrap();
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-3".into() });
        let other = env.conn();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        db.busy_timeout(Duration::from_millis(1800)).unwrap();
        let file = path.clone();
        let orig = before.clone();
        let guard = std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until {
                if std::fs::read(&file).is_ok_and(|b| b != orig) {
                    if let Ok(h) = std::fs::OpenOptions::new().read(true).share_mode(3).open(&file) {
                        return Some(h);
                    }
                }
                std::thread::sleep(Duration::from_millis(3));
            }
            None
        });
        let r = save_detailed(&store, &db, &mut s, &path, 2);
        let lock = guard.join().unwrap();
        other.execute_batch("ROLLBACK").unwrap();
        let intact = std::fs::read(&path).unwrap() == before;
        let backed = std::fs::read_dir(store.root.join("replaced"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|b| std::fs::read(b.path()).ok().as_ref() == Some(&before));
        let auto = store.read_session(&p.id).is_some();
        eprintln!("锁定目标={}, 返回={r:?}, 目标原字节保留={intact}, 备份存在={backed}, 草稿存在={auto}", lock.is_some());
        assert!(r.is_err() && auto, "数据库忙时不可成功或丢失草稿");
        assert!(intact || (backed && !format!("{r:?}").contains("已恢复原状")), "回滚被阻止时必须报告真实状态，提供可恢复备份");
        drop(lock);
    }

    // ================= 第七轮 W1：每份草稿各自的来源，所有恢复入口同一个核对函数
    /// 对磁盘工程的改动方式（矩阵的一行）
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum DiskState {
        Unchanged,
        SameIdExternal,
        OtherId,
        MissingBase,
        BadJson,
    }
    const STATES: [DiskState; 5] =
        [DiskState::Unchanged, DiskState::SameIdExternal, DiskState::OtherId, DiskState::MissingBase, DiskState::BadJson];

    fn mutate_disk(env: &Env, st: DiskState, a: &ProjectV1) {
        let path = env.a_path();
        match st {
            DiskState::Unchanged | DiskState::MissingBase => {}
            DiskState::SameIdExternal => {
                let mt = mtime_of(&path);
                let mut x = a.clone();
                x.name = Some("同 ID，外部程序改过".into());
                crate::drafts::write_atomic(&path, x.to_json_pretty().as_bytes()).unwrap();
                std::fs::File::options().write(true).open(&path).unwrap().set_modified(mt).unwrap();
            }
            DiskState::OtherId => {
                let mut x = a.clone();
                x.id = "w1-other-project".into();
                crate::drafts::write_atomic(&path, x.to_json_pretty().as_bytes()).unwrap();
            }
            DiskState::BadJson => std::fs::write(&path, b"{ not json").unwrap(),
        }
    }

    /// 去掉来源记录：会话草稿删 `.base.json`；待恢复副本删元数据里的 `base`（模拟旧版本归档 / 断电）
    fn drop_base(store: &DraftStore, id: &str) {
        let _ = std::fs::remove_file(store.root.join(format!("{id}.base.json")));
        for pd in store.list_pending().into_iter().filter(|p| p.project_id == id) {
            let mp = store.pending_dir().join(format!("{}.json", pd.key));
            let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&mp).unwrap()).unwrap();
            v.as_object_mut().unwrap().remove("base");
            std::fs::write(&mp, v.to_string()).unwrap();
        }
    }

    /// 冲突时的三项必验：原字节不变、草稿可找回、另存可重开；并核对映射不变与重启后仍是冲突
    fn assert_protected(env: &Env, name: &str, slot: &mut Slot, before: &Option<Vec<u8>>, c: &ProjectV1) {
        let (store, db) = (env.store(), env.conn());
        let path = env.a_path();
        let map0: Option<String> = db.query_row("SELECT path FROM projects WHERE id=?1", params![c.id], |r| r.get(0)).ok();
        let r = save_detailed(&store, &db, slot, &path, 50);
        assert!(r.is_err(), "{name}: 冲突草稿不得默认写回原位置：{r:?}");
        assert_eq!(std::fs::read(&path).ok(), *before, "{name}: 原路径字节不变");
        let map1: Option<String> = db.query_row("SELECT path FROM projects WHERE id=?1", params![c.id], |r| r.get(0)).ok();
        assert_eq!(map0, map1, "{name}: 映射不变");
        assert!(draft_kept(&store, &c.id, c), "{name}: 草稿可找回");
        let mut copy = save_as_copy(slot, &format!("w1-copy-{}", name.len()), "副本");
        let np = env.d.join(format!("副本-{}.vmproj", name.replace(['/', ' '], "_")));
        save(&store, &db, &mut copy, &np, 51).unwrap();
        assert_eq!(open_file(&env.store(), &np).unwrap().session.project().timeline, c.timeline, "{name}: 另存可重开");
        assert_eq!(std::fs::read(&path).ok(), *before, "{name}: 另存后原路径仍不变");
    }

    fn assert_saved_as_c(env: &Env, name: &str, slot: &mut Slot, c: &ProjectV1) {
        let (store, db) = (env.store(), env.conn());
        let r = save_detailed(&store, &db, slot, &env.a_path(), 52);
        assert!(r.is_ok(), "{name}: 原文件未变的对照应可保存：{r:?}");
        assert_eq!(read_project(&env.a_path()).unwrap(), *c, "{name}");
        assert_eq!(open_file(&env.store(), &env.a_path()).unwrap().session.project(), c, "{name}: 重开一致");
    }

    #[test]
    fn w1_matrix_open_entry() {
        // 入口一：普通打开（会话草稿 C 在打开时归档）→ 恢复 C → 保存
        for st in STATES {
            let name = format!("open/{st:?}");
            let env = Env::new(&format!("w1-open-{st:?}"));
            let (a, c) = crash_with_c(&env);
            if st == DiskState::MissingBase {
                drop_base(&env.store(), &a.id);
            }
            mutate_disk(&env, st, &a);
            let before = std::fs::read(env.a_path()).ok();
            let store = env.store();
            match st {
                DiskState::BadJson => {
                    assert!(open_file(&store, &env.a_path()).is_err(), "{name}");
                    assert_eq!(std::fs::read(env.a_path()).ok(), before);
                    assert!(draft_kept(&store, &a.id, &c), "{name}: 打不开工程时草稿原样保留");
                    // 草稿仍能从其他入口进入（直接找回 → 冲突，只能另存）
                    let mut s = open_session_draft(&store, &env.conn(), &a.id).unwrap();
                    assert!(s.conflict.is_some(), "{name}");
                    assert_protected(&env, &name, &mut s, &before, &c);
                }
                DiskState::OtherId => {
                    // 原路径已是另一个工程：打开的是它，A 的草稿 C 不归它管、原样保留
                    let s = open_file(&store, &env.a_path()).unwrap();
                    assert_eq!(s.session.project().id, "w1-other-project");
                    assert!(s.recovery.is_none(), "{name}");
                    assert!(draft_kept(&store, &a.id, &c), "{name}");
                    let mut d = open_session_draft(&store, &env.conn(), &a.id).unwrap();
                    assert!(d.conflict.is_some(), "{name}");
                    assert_protected(&env, &name, &mut d, &before, &c);
                }
                _ => {
                    let mut s = open_file(&store, &env.a_path()).unwrap();
                    let rec = s.recovery.clone().expect("C 归档并提示");
                    assert_eq!(rec.source_conflict.is_some(), st != DiskState::Unchanged, "{name}: 提示是否说明来源不可靠 {rec:?}");
                    let rv = s.session.revision();
                    resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
                    assert_eq!(s.session.project(), &c, "{name}: 草稿可以查看、继续编辑");
                    if st == DiskState::Unchanged {
                        assert!(s.conflict.is_none());
                        assert_saved_as_c(&env, &name, &mut s, &c);
                    } else {
                        assert!(s.conflict.is_some(), "{name}");
                        assert_protected(&env, &name, &mut s, &before, &c);
                    }
                }
            }
        }
    }

    #[test]
    fn w1_matrix_pending_entry() {
        // 入口二：先打开 A 把 C 归档、稍后处理、关闭；之后磁盘变化；重启从待恢复列表重开 → 恢复 → 保存
        for st in STATES {
            let name = format!("pending/{st:?}");
            let env = Env::new(&format!("w1-pend-{st:?}"));
            let (a, c) = crash_with_c(&env);
            let key = {
                let store = env.store();
                let mut s = open_file(&store, &env.a_path()).unwrap();
                let k = s.recovery.as_ref().unwrap().key.clone();
                assert!(s.recovery.as_ref().unwrap().source_conflict.is_none(), "{name}: 归档时来源可靠");
                resolve_recovery(&store, &mut s, "later", None).unwrap();
                k
            };
            if st == DiskState::MissingBase {
                drop_base(&env.store(), &a.id);
            }
            mutate_disk(&env, st, &a);
            let before = std::fs::read(env.a_path()).ok();
            let store = env.store();
            let mut s = reopen_pending(&store, &env.conn(), &key).unwrap_or_else(|e| panic!("{name}: 待恢复项必须能进入：{e:?}"));
            let rv = s.session.revision();
            resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
            assert_eq!(s.session.project(), &c, "{name}");
            if st == DiskState::Unchanged {
                assert!(s.conflict.is_none(), "{name}");
                assert_saved_as_c(&env, &name, &mut s, &c);
            } else {
                assert!(s.conflict.is_some(), "{name}");
                assert_protected(&env, &name, &mut s, &before, &c);
            }
        }
    }

    #[test]
    fn w1_matrix_in_memory_and_direct_entries() {
        // 入口三：工程已在内存时从列表进入（命令层只换提示）；入口四：直接找回会话草稿
        for st in STATES {
            let name = format!("memory/{st:?}");
            let env = Env::new(&format!("w1-mem-{st:?}"));
            let (a, c) = crash_with_c(&env);
            let store = env.store();
            let mut s = open_file(&store, &env.a_path()).unwrap();
            let key = s.recovery.as_ref().unwrap().key.clone();
            resolve_recovery(&store, &mut s, "later", None).unwrap();
            if st == DiskState::MissingBase {
                drop_base(&store, &a.id);
            }
            mutate_disk(&env, st, &a);
            let before = std::fs::read(env.a_path()).ok();
            s.recovery = Some(pending_recovery(&store.find_pending(&key).unwrap(), None));
            annotate_recovery(&store, &mut s);
            assert_eq!(s.recovery.as_ref().unwrap().source_conflict.is_some(), st != DiskState::Unchanged, "{name}");
            let rv = s.session.revision();
            resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
            if st == DiskState::Unchanged {
                assert_saved_as_c(&env, &name, &mut s, &c);
            } else {
                assert!(s.conflict.is_some(), "{name}");
                assert_protected(&env, &name, &mut s, &before, &c);
            }
        }
        for st in STATES {
            let name = format!("direct/{st:?}");
            let env = Env::new(&format!("w1-direct-{st:?}"));
            let (a, c) = crash_with_c(&env);
            if st == DiskState::MissingBase {
                drop_base(&env.store(), &a.id);
            }
            mutate_disk(&env, st, &a);
            let before = std::fs::read(env.a_path()).ok();
            let mut s = open_session_draft(&env.store(), &env.conn(), &a.id).unwrap();
            assert_eq!(s.session.project(), &c);
            if st == DiskState::Unchanged {
                assert!(s.conflict.is_none(), "{name}");
                assert_saved_as_c(&env, &name, &mut s, &c);
            } else {
                assert!(s.conflict.is_some(), "{name}");
                assert_protected(&env, &name, &mut s, &before, &c);
            }
        }
    }

    #[test]
    fn w1_two_pendings_based_on_different_versions() {
        // B 基于 A；之后保存成 A2；C 基于 A2。磁盘是 A2：恢复 C 可写回，恢复 B 只能另存
        let env = Env::new("w1-two");
        let path = env.a_path();
        let (a, b) = crash_with_c(&env); // B = 基于 A 的会话草稿
        let store = env.store();
        let db = env.conn();
        let mut s = open_file(&store, &path).unwrap();
        let kb = s.recovery.as_ref().unwrap().key.clone();
        resolve_recovery(&store, &mut s, "later", None).unwrap();
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-1".into() });
        save(&store, &db, &mut s, &path, 10).unwrap(); // 磁盘 A2
        let a2 = std::fs::read(&path).unwrap();
        edit(&mut s, &store, Edit::Move { segment_id: "seg-3".into(), to_index: 0 });
        let c = s.session.project().clone(); // 会话草稿 C 基于 A2
        drop(s); // 崩溃
        let store = env.store();
        let mut s = open_file(&store, &path).unwrap();
        let kc = s.recovery.as_ref().unwrap().key.clone();
        assert!(s.recovery.as_ref().unwrap().source_conflict.is_none(), "C 基于磁盘上的 A2");
        resolve_recovery(&store, &mut s, "later", None).unwrap();
        s.recovery = Some(pending_recovery(&store.find_pending(&kb).unwrap(), None));
        annotate_recovery(&store, &mut s);
        assert!(s.recovery.as_ref().unwrap().source_conflict.is_some(), "B 基于旧版 A");
        // 恢复 B：冲突，原文件不变，B 仍在列表
        let rv = s.session.revision();
        resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
        assert_eq!(s.session.project(), &b);
        assert!(matches!(save_detailed(&store, &db, &mut s, &path, 11), Err(SaveError::Conflict(_))));
        assert_eq!(std::fs::read(&path).unwrap(), a2);
        assert!(store.find_pending(&kb).is_some(), "冲突恢复不消费原副本");
        // 关掉（放弃会话），从列表重开 C：可写回
        drop(s);
        let mut s2 = reopen_pending(&env.store(), &env.conn(), &kc).unwrap();
        assert!(s2.recovery.as_ref().unwrap().source_conflict.is_none());
        let rv = s2.session.revision();
        resolve_recovery(&env.store(), &mut s2, "restore", Some(rv)).unwrap();
        assert_eq!(s2.session.project(), &c);
        save(&env.store(), &env.conn(), &mut s2, &path, 12).unwrap();
        assert_eq!(read_project(&path).unwrap(), c);
        assert_ne!(a, c);
    }

    #[test]
    fn w1_disk_changed_after_restore_close_reopen_and_retry() {
        let env = Env::new("w1-after");
        let path = env.a_path();
        let (a, c) = crash_with_c(&env);
        let store = env.store();
        let db = env.conn();
        let mut s = open_file(&store, &path).unwrap();
        let rv = s.session.revision();
        resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
        assert!(s.conflict.is_none(), "来源可靠：正常恢复");
        // 恢复之后、保存之前外部改盘（同 ID）
        let mut x = a.clone();
        x.name = Some("恢复后外改".into());
        crate::drafts::write_atomic(&path, x.to_json_pretty().as_bytes()).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(save_detailed(&store, &db, &mut s, &path, 20), Err(SaveError::Conflict(_))));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(draft_kept(&store, &a.id, &c));
        // 重启：直接找回会话草稿 → 冲突（草稿来源是 A，磁盘已是 A′）
        let again = open_session_draft(&env.store(), &env.conn(), &a.id).unwrap();
        assert!(again.conflict.is_some());

        // 冲突恢复后关闭放弃，再从列表重开：草稿仍在、仍是冲突；恢复写入失败后重试
        let env = Env::new("w1-close");
        let path = env.a_path();
        let (a, c) = crash_with_c(&env);
        let mut x = a.clone();
        x.name = Some("外改".into());
        crate::drafts::write_atomic(&path, x.to_json_pretty().as_bytes()).unwrap();
        let before = std::fs::read(&path).unwrap();
        let store = env.store();
        let mut s = open_file(&store, &path).unwrap();
        let key = s.recovery.as_ref().unwrap().key.clone();
        let mut failing = env.store();
        failing.fail_session_write = true;
        let rv = s.session.revision();
        assert!(matches!(resolve_recovery(&failing, &mut s, "restore", Some(rv)), Err(RecoveryError::Io(_))));
        assert!(s.conflict.is_none() && s.recovery.is_some(), "失败不改会话");
        resolve_recovery(&store, &mut s, "restore", Some(rv)).unwrap();
        assert!(s.conflict.is_some());
        store.clear_session(&a.id, s.autosave_sha.as_deref()); // 关闭时选择放弃
        drop(s);
        assert!(env.store().find_pending(&key).is_some(), "放弃会话后草稿仍在列表");
        let mut s = reopen_pending(&env.store(), &env.conn(), &key).unwrap();
        assert!(s.recovery.as_ref().unwrap().source_conflict.is_some());
        let rv = s.session.revision();
        resolve_recovery(&env.store(), &mut s, "restore", Some(rv)).unwrap();
        assert_eq!(s.session.project(), &c);
        assert!(save_detailed(&env.store(), &env.conn(), &mut s, &path, 30).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    // ================= 第七轮 W2：备份按完整工程 ID 精确归属
    fn backups_of(env: &Env, id: &str) -> Vec<(i64, u64, PathBuf)> {
        let mut v: Vec<_> = std::fs::read_dir(env.store().root.join("replaced"))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let (o, ms, seq) = parse_backup_name(&e.file_name().to_string_lossy())?;
                        (o == id).then(|| (ms, seq, e.path()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn w2_backups_exact_owner_prefix_case_same_ms_and_restore_oldest_newest() {
        let env = Env::new("w2");
        let (store, db) = (env.store(), env.conn());
        let mut versions: std::collections::HashMap<String, Vec<Vec<u8>>> = Default::default();
        for id in ["sample", "sample-0", "Sample", "sample-"] {
            let mut p = ProjectV1::from_json(SAMPLE).unwrap();
            p.id = id.to_string();
            let path = env.d.join(format!("{}.vmproj", hex::encode(id)));
            let mut s = Slot::new(EditSession::new(p), None, true);
            save(&store, &db, &mut s, &path, 1_000).unwrap();
            let mut seen = vec![std::fs::read(&path).unwrap()];
            for i in 0..7 {
                // 交替改名，保证每次内容不同；前三次用同一个毫秒（同时间生成）
                let r = s.session.revision();
                s.session.apply(r, &Edit::Rename { name: format!("{id} v{i}") }).unwrap();
                s.dirty = true;
                save(&store, &db, &mut s, &path, if i < 3 { 2_000 } else { 2_000 + i }).unwrap();
                seen.push(std::fs::read(&path).unwrap());
            }
            versions.insert(id.into(), seen);
        }
        for (id, seen) in &versions {
            let b = backups_of(&env, id);
            assert_eq!(b.len(), 5, "{id}: 每个工程保留最近 5 份");
            // 内容逐份核对：应是第 3..=7 次保存前的旧版（seen[2..7]）
            for (k, (_, _, p)) in b.iter().enumerate() {
                assert_eq!(std::fs::read(p).unwrap(), seen[k + 2], "{id} 第 {k} 份备份内容");
            }
            // 真正恢复最旧与最新两份：放回原位置后打开
            for pick in [0, 4] {
                let restore_to = env.d.join(format!("restore-{}-{pick}.vmproj", hex::encode(id)));
                std::fs::copy(&b[pick].2, &restore_to).unwrap();
                let back = open_file(&env.store(), &restore_to).unwrap();
                assert_eq!(back.session.project(), &ProjectV1::from_json(std::str::from_utf8(&seen[pick + 2]).unwrap()).unwrap());
            }
        }
    }

    #[test]
    fn w2_unknown_and_corrupt_backups_kept_failure_does_not_prune() {
        let env = Env::new("w2-unknown");
        let (store, db) = (env.store(), env.conn());
        let dir = store.root.join("replaced");
        std::fs::create_dir_all(&dir).unwrap();
        // 旧格式（无法可靠认领）、无法解析的新格式名、内容损坏的本工程备份
        std::fs::write(dir.join("sample-1700000000000.vmproj"), b"legacy").unwrap();
        std::fs::write(dir.join("v2~zz~0000000000001~0001.vmproj"), b"bad-name").unwrap();
        std::fs::write(dir.join(backup_name("sample", 1, 1)), b"{corrupt").unwrap();
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.id = "sample".into();
        let path = env.d.join("s.vmproj");
        let mut s = Slot::new(EditSession::new(p), None, true);
        save(&store, &db, &mut s, &path, 10).unwrap();
        for i in 0..7 {
            let r = s.session.revision();
            s.session.apply(r, &Edit::Rename { name: format!("v{i}") }).unwrap();
            s.dirty = true;
            save(&store, &db, &mut s, &path, 20 + i).unwrap();
        }
        assert!(dir.join("sample-1700000000000.vmproj").exists());
        assert!(dir.join("v2~zz~0000000000001~0001.vmproj").exists());
        assert!(dir.join(backup_name("sample", 1, 1)).exists(), "内容损坏的不算有效备份，也不删除");
        let valid = backups_of(&env, "sample").into_iter().filter(|(_, _, p)| std::fs::read(p).unwrap() != b"{corrupt").count();
        assert_eq!(valid, 5);
        // 登记失败：新备份留下、不做清理；解除后重试成功才清理
        db.execute_batch("CREATE TEMP TRIGGER w2_fail BEFORE UPDATE ON projects BEGIN SELECT RAISE(ABORT, 'w2_fail'); END;").unwrap();
        let r = s.session.revision();
        s.session.apply(r, &Edit::Rename { name: "fail".into() }).unwrap();
        s.dirty = true;
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(save_detailed(&store, &db, &mut s, &path, 40), Err(SaveError::Db(_))));
        assert_eq!(std::fs::read(&path).unwrap(), before, "已恢复原状");
        let n_fail = backups_of(&env, "sample").len();
        assert_eq!(n_fail, 7, "失败时不清理（5 份有效 + 损坏 1 + 本次 1）");
        db.execute_batch("DROP TRIGGER w2_fail").unwrap();
        save(&store, &db, &mut s, &path, 41).unwrap();
        let valid = backups_of(&env, "sample").into_iter().filter(|(_, _, p)| std::fs::read(p).unwrap() != b"{corrupt").count();
        assert_eq!(valid, 5);
    }

    // ================= 第七轮 W3：回滚结果读回核实，失败如实报告
    fn saved_a_then_edit(env: &Env) -> (Slot, Vec<u8>) {
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let (store, db) = (env.store(), env.conn());
        let mut s = Slot::new(EditSession::new(a), None, true);
        save(&store, &db, &mut s, &env.a_path(), 1).unwrap();
        let before = std::fs::read(env.a_path()).unwrap();
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-3".into() });
        (s, before)
    }

    fn has_backup_of(env: &Env, bytes: &[u8]) -> bool {
        std::fs::read_dir(env.store().root.join("replaced"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| std::fs::read(e.path()).ok().as_deref() == Some(bytes))
    }

    #[test]
    fn w3_rollback_failure_reports_truth_restart_and_retry() {
        let env = Env::new("w3-fail");
        let (mut s, before) = saved_a_then_edit(&env);
        let (store, db) = (env.store(), env.conn());
        let want = s.session.project().clone();
        FAIL_AFTER_WRITE.with(|f| f.set(true));
        FAIL_ROLLBACK.with(|f| f.set(true));
        let r = save_detailed(&store, &db, &mut s, &env.a_path(), 2);
        FAIL_AFTER_WRITE.with(|f| f.set(false));
        FAIL_ROLLBACK.with(|f| f.set(false));
        let msg = format!("{}", r.as_ref().unwrap_err());
        assert!(matches!(r, Err(SaveError::RollbackFailed(_))), "{r:?}");
        assert!(msg.contains("文件未还原") && !msg.contains("已恢复原状"), "{msg}");
        assert_ne!(std::fs::read(env.a_path()).unwrap(), before, "注入下文件确实没还原");
        assert!(has_backup_of(&env, &before), "原版本有可恢复备份");
        assert!(store.read_session(&want.id).is_some() && s.dirty, "草稿保留");
        assert!(s.unrestored.is_some() && read_journal(&store, &env.a_path()).is_some(), "记录保留");
        // 重启检查：打开时提示上次保存没有完成，回滚副本与备份都在
        let j = read_journal(&env.store(), &env.a_path()).unwrap();
        assert_eq!(j.stage, "rollback_failed");
        assert!(Path::new(j.rollback.as_ref().unwrap()).exists());
        let re = open_file(&env.store(), &env.a_path()).unwrap();
        assert!(re.recovery.as_ref().and_then(|r| r.error.clone()).is_some_and(|e| e.contains("上次保存没有完成")));
        // 解除故障后重试：先还原（读回核实），再正常保存
        save(&store, &db, &mut s, &env.a_path(), 3).unwrap();
        assert!(s.unrestored.is_none() && read_journal(&store, &env.a_path()).is_none());
        assert_eq!(read_project(&env.a_path()).unwrap(), want);
        assert!(!Path::new(j.rollback.as_ref().unwrap()).exists(), "回滚副本已用掉");
    }

    #[test]
    fn w3_target_replaced_again_is_not_overwritten() {
        let env = Env::new("w3-again");
        let (mut s, before) = saved_a_then_edit(&env);
        let (store, db) = (env.store(), env.conn());
        db.execute_batch("CREATE TEMP TRIGGER w3_db BEFORE UPDATE ON projects BEGIN SELECT RAISE(ABORT, 'w3_db'); END;").unwrap();
        AFTER_REPLACE.with(|h| h.set(Some(|p: &Path| std::fs::write(p, b"external program wrote this").unwrap())));
        let r = save_detailed(&store, &db, &mut s, &env.a_path(), 2);
        AFTER_REPLACE.with(|h| h.set(None));
        assert!(matches!(&r, Err(SaveError::RollbackFailed(m)) if m.contains("又被其他程序改写")), "{r:?}");
        assert_eq!(std::fs::read(env.a_path()).unwrap(), b"external program wrote this", "之后出现的外部内容不被覆盖");
        assert!(has_backup_of(&env, &before));
        assert!(store.read_session(&s.session.project().id).is_some());
        // 重试：仍然不碰外部内容，如实报告
        db.execute_batch("DROP TRIGGER w3_db").unwrap();
        assert!(matches!(save_detailed(&store, &db, &mut s, &env.a_path(), 3), Err(SaveError::RollbackFailed(_))));
        assert_eq!(std::fs::read(env.a_path()).unwrap(), b"external program wrote this");
    }

    #[test]
    fn w3_new_file_undo_failure_and_db_busy_control() {
        // 新建目标：登记失败且删除新文件失败 → 如实报告；重试先删再建
        let env = Env::new("w3-new");
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let (store, db) = (env.store(), env.conn());
        let mut s = Slot::new(EditSession::new(a.clone()), None, true);
        FAIL_AFTER_WRITE.with(|f| f.set(true));
        FAIL_ROLLBACK.with(|f| f.set(true));
        let r = save_detailed(&store, &db, &mut s, &env.a_path(), 1);
        FAIL_AFTER_WRITE.with(|f| f.set(false));
        FAIL_ROLLBACK.with(|f| f.set(false));
        assert!(matches!(&r, Err(SaveError::RollbackFailed(m)) if m.contains("文件未还原")), "{r:?}");
        assert!(env.a_path().exists());
        save(&store, &db, &mut s, &env.a_path(), 2).unwrap();
        assert_eq!(read_project(&env.a_path()).unwrap(), a);
        // 对照：数据库忙（另一连接持有写锁）→ 登记失败，文件真正恢复原状（读回核实），解除后重试成功
        let env = Env::new("w3-busy");
        let (mut s, before) = saved_a_then_edit(&env);
        let (store, db) = (env.store(), env.conn());
        let other = env.conn();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        db.busy_timeout(std::time::Duration::from_millis(200)).unwrap();
        let r = save_detailed(&store, &db, &mut s, &env.a_path(), 2);
        assert!(matches!(&r, Err(SaveError::Db(m)) if m.contains("已恢复原状")), "{r:?}");
        assert_eq!(std::fs::read(env.a_path()).unwrap(), before);
        other.execute_batch("ROLLBACK").unwrap();
        save(&store, &db, &mut s, &env.a_path(), 3).unwrap();
        assert!(read_journal(&store, &env.a_path()).is_none());
    }

    #[test]
    fn w3_crash_after_replace_keeps_backup_and_reports_on_restart() {
        let env = Env::new("w3-crash");
        let (mut s, before) = saved_a_then_edit(&env);
        let (store, db) = (env.store(), env.conn());
        AFTER_REPLACE.with(|h| h.set(Some(|_: &Path| panic!("模拟进程在登记前退出"))));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| save_detailed(&store, &db, &mut s, &env.a_path(), 2)));
        AFTER_REPLACE.with(|h| h.set(None));
        assert!(r.is_err());
        let j = read_journal(&env.store(), &env.a_path()).expect("阶段记录留在磁盘");
        assert_eq!(j.stage, "replaced");
        assert!(has_backup_of(&env, &before));
        let re = open_file(&env.store(), &env.a_path()).unwrap();
        let note = re.recovery.as_ref().and_then(|r| r.error.clone()).unwrap_or_default();
        assert!(note.contains("上次保存没有完成"), "{note}");
        assert!(Path::new(j.rollback.as_ref().unwrap()).exists(), "不自动删除回滚副本");
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "设置 VM_TEST_OTHER_DEVICE 为与临时目录不同文件系统（另一卷）的可写目录"]
    fn w3_cross_device_store_db_rollback() {
        // Linux 版跨卷：草稿与长期备份在另一个文件系统（st_dev 不同），工程在临时目录；登记失败必须真正还原
        use std::os::unix::fs::MetadataExt;
        let env = Env::new("w3-xdev");
        let other = PathBuf::from(std::env::var_os("VM_TEST_OTHER_DEVICE").unwrap()).join(format!("w3-xdev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&other);
        std::fs::create_dir_all(&other).unwrap();
        assert_ne!(std::fs::metadata(&other).unwrap().dev(), std::fs::metadata(&env.d).unwrap().dev(), "需要两个文件系统");
        let (store, db) = (DraftStore::new(other.join(".autosave")), env.conn());
        let mut s = Slot::new(EditSession::new(ProjectV1::from_json(SAMPLE).unwrap()), None, true);
        save(&store, &db, &mut s, &env.a_path(), 1).unwrap();
        let before = std::fs::read(env.a_path()).unwrap();
        edit(&mut s, &store, Edit::Remove { segment_id: "seg-3".into() });
        db.execute_batch("CREATE TEMP TRIGGER xdev BEFORE UPDATE ON projects BEGIN SELECT RAISE(ABORT,'xdev'); END;").unwrap();
        let r = save_detailed(&store, &db, &mut s, &env.a_path(), 2);
        let backed =
            std::fs::read_dir(other.join(".autosave/replaced")).unwrap().flatten().any(|e| std::fs::read(e.path()).unwrap() == before);
        eprintln!("跨文件系统：返回={r:?}，原字节保留={}，另一卷备份存在={backed}", std::fs::read(env.a_path()).unwrap() == before);
        assert!(matches!(&r, Err(SaveError::Db(m)) if m.contains("已恢复原状")));
        assert_eq!(std::fs::read(env.a_path()).unwrap(), before);
        assert!(backed && store.read_session(&s.session.project().id).is_some());
        let _ = std::fs::remove_dir_all(&other);
    }
}
