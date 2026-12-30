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
    let project = read_project(path)?;
    let id = project.id.clone();
    let mut slot = Slot::new(EditSession::new(project), Some(path.to_path_buf()), false);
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
        Some(f) => Slot::new(EditSession::new(read_project(f)?), Some(f.clone()), false),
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

/// 直接打开会话草稿（崩溃找回）：由本会话接管这份草稿。
pub fn open_session_draft(store: &DraftStore, conn: &Connection, id: &str) -> Result<Slot, OpenError> {
    let auto = store.session_path(id);
    let t = std::fs::read_to_string(&auto).map_err(|e| OpenError::Io(format!("草稿不可读：{e}")))?;
    let p = ProjectV1::from_json(&t).map_err(|e| OpenError::Invalid(format!("草稿无效：{e}")))?;
    let mut slot = Slot::new(EditSession::new(p), saved_path(conn, id), true);
    slot.autosave_sha = Some(sha(t.as_bytes()));
    Ok(slot)
}

/// 写入工程文件并登记到 projects 表。只读、目标由更新的程序写入时拒绝。
pub fn save(store: &DraftStore, conn: &Connection, slot: &mut Slot, target: &Path, now_ms: i64) -> Result<(), String> {
    check_save(slot)?;
    if let Ok(t) = std::fs::read_to_string(target) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
            if v["version"].as_u64().unwrap_or(1) > vm_core::project::PROJECT_VERSION as u64 {
                return Err("目标文件由更新的程序创建，不能覆盖；请另存为新文件".into());
            }
        }
    }
    let json = slot.session.project().to_json_pretty();
    crate::drafts::write_atomic(target, json.as_bytes()).map_err(|e| format!("保存失败（草稿仍保留）：{e}"))?;
    let p = slot.session.project();
    conn.execute(
        "INSERT INTO projects(id, path, name, updated_ms) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET path=excluded.path, name=excluded.name, updated_ms=excluded.updated_ms",
        params![p.id, target.to_string_lossy(), p.name, now_ms],
    )
    .map_err(|e| format!("数据库错误：{e}"))?;
    store.clear_session(&p.id, slot.autosave_sha.as_deref());
    slot.path = Some(target.to_path_buf());
    slot.dirty = false;
    slot.recovery = None;
    slot.autosave_sha = None;
    Ok(())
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
}
