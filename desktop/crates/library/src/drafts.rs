//! 工程草稿：当前会话的自动保存与「待处理的恢复副本」分开存放。
//!
//! - 会话草稿 `<root>/<工程ID>.vmproj`：本次打开的工程自动保存的位置，手动保存成功后由本会话清理。
//!   清理前核对文件仍是本会话最后写入的那份（内容摘要），别的会话或旧版本写的不动。
//! - 待处理副本 `<root>/pending/<工程ID>-<时间>-<序号>.vmproj` + 同名 `.json` 元数据：打开工程时发现比工程文件新的
//!   草稿，先原子移到这里并写元数据，成功后才允许继续编辑；之后的自动保存、手动保存都不会碰它。
//!   只在用户明确「恢复」（内容已转为会话草稿后）或「放弃」时删除。
//! - 文件名带时间与序号，不可变；同一工程连续出现两份待处理副本会并存。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use vm_core::ProjectV1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    /// 文件名（不含扩展名），作为恢复列表里的键
    pub key: String,
    pub project_id: String,
    pub name: Option<String>,
    pub path: String,
    /// 归档时间（毫秒）与原草稿修改时间
    pub archived_ms: i64,
    pub draft_ms: Option<i64>,
    pub source: String,
    pub segments: usize,
    pub sha256: String,
    /// 第七轮 W1：这份草稿当初基于哪一份磁盘工程（来源路径、来源内容摘要、文件身份）。
    /// 每份待恢复副本各自持久化，归档时从会话草稿的来源记录转移过来，只有记录的草稿摘要与归档内容一致才转移。
    /// 缺失（旧版本归档、来源记录丢失、断电）= 来源不可靠：恢复后不能默认写回原工程。
    #[serde(default)]
    pub base: Option<DraftBase>,
}

/// 草稿来源：草稿编辑开始时它所基于的磁盘工程文件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftBase {
    /// 规范路径
    pub path: String,
    /// 当时磁盘工程文件的内容摘要
    pub sha: String,
    /// 当时的文件身份（卷号 + 文件号等），用于短名/长名等不同写法的同一文件比对
    #[serde(default)]
    pub ident: Option<vm_core::SourceIdent>,
}

pub struct DraftStore {
    pub root: PathBuf,
    /// 测试注入：归档失败（应用里由环境变量 VM_FAIL_ARCHIVE 打开）
    pub fail_archive: bool,
    /// 测试注入：写会话草稿失败（应用里由环境变量 VM_FAIL_SESSION_WRITE 打开）
    pub fail_session_write: bool,
}

static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn mtime_ms(p: &Path) -> Option<i64> {
    std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as i64)
}

/// 同目录临时文件 + fsync + 原子替换。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

impl DraftStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        DraftStore {
            root: root.into(),
            fail_archive: std::env::var_os("VM_FAIL_ARCHIVE").is_some(),
            fail_session_write: std::env::var_os("VM_FAIL_SESSION_WRITE").is_some(),
        }
    }
    pub fn session_path(&self, project_id: &str) -> PathBuf {
        self.root.join(format!("{project_id}.vmproj"))
    }
    pub fn pending_dir(&self) -> PathBuf {
        self.root.join("pending")
    }

    /// 写会话草稿，返回写入内容的摘要（会话据此判断以后能不能清理）。
    pub fn write_session(&self, p: &ProjectV1) -> std::io::Result<String> {
        let json = p.to_json_pretty();
        write_atomic(&self.session_path(&p.id), json.as_bytes())?;
        Ok(sha(json.as_bytes()))
    }

    /// 清理会话草稿：只有文件内容仍是 `owned_sha` 时才删。返回是否删除。
    pub fn clear_session(&self, project_id: &str, owned_sha: Option<&str>) -> bool {
        let p = self.session_path(project_id);
        let Some(owned) = owned_sha else { return false };
        match std::fs::read(&p) {
            Ok(b) if sha(&b) == owned => {
                let ok = std::fs::remove_file(&p).is_ok();
                if ok {
                    let _ = std::fs::remove_file(self.base_path(project_id));
                }
                ok
            }
            _ => false,
        }
    }

    fn base_path(&self, project_id: &str) -> PathBuf {
        self.root.join(format!("{project_id}.base.json"))
    }

    /// 记录会话草稿（摘要 `draft_sha`）基于哪一个磁盘文件（规范路径、内容摘要、文件身份）。没有基准时写空。
    pub fn write_session_base(&self, project_id: &str, draft_sha: &str, base: Option<&DraftBase>) {
        let v = serde_json::json!({"draft_sha": draft_sha, "path": base.map(|b| b.path.clone()), "sha": base.map(|b| b.sha.clone()),
            "ident": base.and_then(|b| b.ident.clone())});
        let _ = write_atomic(&self.base_path(project_id), v.to_string().as_bytes());
    }

    /// (草稿摘要, 来源)；没有记录时为 None；有记录但没有来源（未保存过的工程）时来源为 None
    pub fn read_session_base(&self, project_id: &str) -> Option<(String, Option<DraftBase>)> {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(self.base_path(project_id)).ok()?).ok()?;
        let draft = v["draft_sha"].as_str()?.to_string();
        let base = match (v["path"].as_str(), v["sha"].as_str()) {
            (Some(p), Some(h)) => Some(DraftBase {
                path: p.to_string(),
                sha: h.to_string(),
                ident: serde_json::from_value(v["ident"].clone()).ok().flatten(),
            }),
            _ => None,
        };
        Some((draft, base))
    }

    /// 会话草稿（内容摘要 `draft_sha`）的来源：只有来源记录写的就是这份内容时才返回
    pub fn session_base_for(&self, project_id: &str, draft_sha: &str) -> Option<DraftBase> {
        match self.read_session_base(project_id) {
            Some((d, b)) if d == draft_sha => b,
            _ => None,
        }
    }

    /// 读会话草稿（若存在且有效）。
    pub fn read_session(&self, project_id: &str) -> Option<(ProjectV1, i64)> {
        let p = self.session_path(project_id);
        let t = std::fs::read_to_string(&p).ok()?;
        Some((ProjectV1::from_json(&t).ok()?, mtime_ms(&p)?))
    }

    /// 把会话草稿原子移入待处理区并写元数据。没有会话草稿返回 Ok(None)。
    /// 失败时原文件保持原位（rename 未发生）或被移回。
    pub fn archive_session(&self, project_id: &str, source: &str) -> std::io::Result<Option<Pending>> {
        let src = self.session_path(project_id);
        let bytes = match std::fs::read(&src) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let pr = ProjectV1::from_json(&String::from_utf8_lossy(&bytes)).ok();
        let draft_ms = mtime_ms(&src);
        // 来源随草稿一起转移（只认写的就是这份内容的来源记录）
        let base = self.session_base_for(project_id, &sha(&bytes));
        let dir = self.pending_dir();
        std::fs::create_dir_all(&dir)?;
        let key = format!("{project_id}-{}-{}", now_ms(), SEQ.fetch_add(1, Ordering::SeqCst));
        let dst = dir.join(format!("{key}.vmproj"));
        if self.fail_archive {
            return Err(std::io::Error::other("归档失败（测试注入）"));
        }
        std::fs::rename(&src, &dst)?;
        let meta = Pending {
            key: key.clone(),
            project_id: project_id.to_string(),
            name: pr.as_ref().and_then(|p| p.name.clone()),
            path: dst.to_string_lossy().to_string(),
            archived_ms: now_ms(),
            draft_ms,
            source: source.to_string(),
            segments: pr.as_ref().map_or(0, |p| p.timeline.len()),
            sha256: sha(&bytes),
            base,
        };
        if let Err(e) = write_atomic(&dir.join(format!("{key}.json")), serde_json::to_string_pretty(&meta).unwrap().as_bytes()) {
            // 元数据写不了：把草稿移回原处，保持原状
            let _ = std::fs::rename(&dst, &src);
            return Err(e);
        }
        // 会话位置已空：旧的来源记录不再对应任何草稿
        let _ = std::fs::remove_file(self.base_path(project_id));
        Ok(Some(meta))
    }

    /// 列出待处理副本（元数据缺失的也列出，内容摘要现算；损坏的照列，由界面显示无法读取）。
    pub fn list_pending(&self) -> Vec<Pending> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(self.pending_dir()) else { return out };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().map_or(true, |x| x != "vmproj") {
                continue;
            }
            let key = p.file_stem().unwrap().to_string_lossy().to_string();
            let meta: Option<Pending> = std::fs::read_to_string(p.with_extension("json")).ok().and_then(|t| serde_json::from_str(&t).ok());
            match meta {
                Some(m) => out.push(m),
                None => {
                    let bytes = std::fs::read(&p).unwrap_or_default();
                    let pr = ProjectV1::from_json(&String::from_utf8_lossy(&bytes)).ok();
                    out.push(Pending {
                        project_id: pr.as_ref().map(|p| p.id.clone()).unwrap_or_default(),
                        name: pr.as_ref().and_then(|p| p.name.clone()),
                        path: p.to_string_lossy().to_string(),
                        archived_ms: mtime_ms(&p).unwrap_or(0),
                        draft_ms: mtime_ms(&p),
                        source: "unknown".into(),
                        segments: pr.as_ref().map_or(0, |p| p.timeline.len()),
                        sha256: sha(&bytes),
                        key,
                        base: None,
                    });
                }
            }
        }
        out.sort_by_key(|p| p.archived_ms);
        out
    }

    pub fn find_pending(&self, key: &str) -> Option<Pending> {
        self.list_pending().into_iter().find(|p| p.key == key)
    }

    /// 读取待处理副本，并核对内容与归档时一致。
    pub fn load_pending(&self, key: &str) -> Result<ProjectV1, String> {
        let m = self.find_pending(key).ok_or("找不到这份草稿")?;
        let bytes = std::fs::read(&m.path).map_err(|e| format!("草稿不可读：{e}"))?;
        if sha(&bytes) != m.sha256 {
            return Err("草稿内容与归档时不一致，已保留原文件".into());
        }
        ProjectV1::from_json(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("草稿无效：{e}"))
    }

    /// 删除一份待处理副本（用户明确恢复完成或放弃时）。
    pub fn remove_pending(&self, key: &str) -> bool {
        let dir = self.pending_dir();
        let a = std::fs::remove_file(dir.join(format!("{key}.vmproj"))).is_ok();
        let _ = std::fs::remove_file(dir.join(format!("{key}.json")));
        a
    }
}

/// 会话草稿的状态：不存在、可读、读不了、格式无法解析、由更新的程序写的。后三种都要原样保护，不能当成「没有」。
#[derive(Debug)]
pub enum DraftProbe {
    None,
    Readable {
        project: ProjectV1,
        ms: Option<i64>,
        sha: String,
    },
    /// 文件在但读不了（权限、占用等）
    Unreadable {
        reason: String,
    },
    /// 读到了字节但不是有效工程（损坏 JSON、字段缺失）
    Corrupt {
        reason: String,
        sha: String,
    },
    /// 更新的程序写的工程格式
    Newer {
        version: u32,
        sha: String,
    },
}

/// 恢复一份待处理草稿的结果
#[derive(Debug, Clone)]
pub struct Restored {
    pub project: ProjectV1,
    /// 恢复前把当前编辑另存成的待处理副本（当前没有未保存内容时为空）
    pub saved_current: Option<Pending>,
    /// 新会话草稿的摘要（由本会话接管）
    pub session_sha: String,
    /// 写入前从磁盘移走保全的会话草稿（不是本会话写的、尚未归档的那份）
    pub protected_disk: Option<Pending>,
}

impl DraftStore {
    pub fn probe_session(&self, project_id: &str) -> DraftProbe {
        let p = self.session_path(project_id);
        let bytes = match std::fs::read(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return DraftProbe::None,
            Err(e) => return DraftProbe::Unreadable { reason: e.to_string() },
        };
        let h = sha(&bytes);
        let text = match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(_) => return DraftProbe::Corrupt { reason: "不是有效的文本".into(), sha: h },
        };
        match ProjectV1::from_json(&text) {
            Ok(project) => DraftProbe::Readable { project, ms: mtime_ms(&p), sha: h },
            Err(vm_core::project::ProjectError::NewerVersion(v)) => DraftProbe::Newer { version: v, sha: h },
            Err(e) => DraftProbe::Corrupt { reason: e.to_string(), sha: h },
        }
    }

    /// 把内存里的工程（例如恢复前的当前编辑）另存为一份新的待处理副本。不碰会话草稿。
    pub fn archive_project(&self, p: &ProjectV1, source: &str) -> std::io::Result<Pending> {
        self.archive_project_with(p, source, None)
    }

    /// 同 `archive_project`，同时记下这份内容的来源（当前编辑基于的磁盘工程）
    pub fn archive_project_with(&self, p: &ProjectV1, source: &str, base: Option<&DraftBase>) -> std::io::Result<Pending> {
        if self.fail_archive {
            return Err(std::io::Error::other("归档失败（测试注入）"));
        }
        let dir = self.pending_dir();
        std::fs::create_dir_all(&dir)?;
        let key = format!("{}-{}-{}", p.id, now_ms(), SEQ.fetch_add(1, Ordering::SeqCst));
        let dst = dir.join(format!("{key}.vmproj"));
        let json = p.to_json_pretty();
        write_atomic(&dst, json.as_bytes())?;
        let meta = Pending {
            key: key.clone(),
            project_id: p.id.clone(),
            name: p.name.clone(),
            path: dst.to_string_lossy().to_string(),
            archived_ms: now_ms(),
            draft_ms: None,
            source: source.to_string(),
            segments: p.timeline.len(),
            sha256: sha(json.as_bytes()),
            base: base.cloned(),
        };
        if let Err(e) = write_atomic(&dir.join(format!("{key}.json")), serde_json::to_string_pretty(&meta).unwrap().as_bytes()) {
            let _ = std::fs::remove_file(&dst);
            return Err(e);
        }
        Ok(meta)
    }

    /// 恢复待处理副本 `key` 到当前会话（工程 ID 必须相同）。顺序：
    /// 1. 核对调用方看到的版本号（`expected_revision`），不符拒绝；
    /// 2. 读出并校验 B（摘要与归档时一致）；
    /// 3. 当前会话有未保存内容或撤销记录（`protect`）→ 先把当前编辑 C 另存为独立待处理副本；
    /// 4. 原子写入会话草稿 B；失败 → 删除第 3 步刚建的副本，内存与文件保持原样；
    /// 5. 成功后才删除已消费的 B。调用方随后用返回的工程替换内存会话。
    pub fn restore_pending(
        &self,
        current: &vm_core::EditSession,
        expected_revision: u64,
        protect: bool,
        key: &str,
        owned_sha: Option<&str>,
    ) -> Result<Restored, RestoreError> {
        self.restore_pending_ext(current, expected_revision, protect, key, owned_sha, None, true)
    }

    /// 第七轮 W1：`current_base` 是当前编辑的来源（另存当前编辑时一并记下）；`consume=false` 时恢复后仍保留这份
    /// 待恢复副本（来源对不上原工程的「冲突恢复」：内容只能另存，原副本留在列表里，关闭放弃也找得回）。
    #[allow(clippy::too_many_arguments)]
    pub fn restore_pending_ext(
        &self,
        current: &vm_core::EditSession,
        expected_revision: u64,
        protect: bool,
        key: &str,
        owned_sha: Option<&str>,
        current_base: Option<&DraftBase>,
        consume: bool,
    ) -> Result<Restored, RestoreError> {
        if current.revision() != expected_revision {
            return Err(RestoreError::Stale);
        }
        let id = current.project().id.clone();
        let meta = self.find_pending(key).ok_or_else(|| RestoreError::Io("找不到这份草稿（可能已经恢复或放弃）".into()))?;
        if meta.project_id != id {
            return Err(RestoreError::Io("这份草稿属于另一个工程".into()));
        }
        let b = self.load_pending(key).map_err(RestoreError::Io)?;
        // 1) 磁盘上的会话草稿：不是本会话写的、和内存与 B 都不同、也还没有同内容的待恢复副本 → 先原样移走保全
        let need_disk = match self.probe_session(&id) {
            DraftProbe::None => false,
            DraftProbe::Readable { project, sha: h, .. } => {
                owned_sha != Some(h.as_str()) && &project != current.project() && project != b && !self.has_pending_sha(&id, &h)
            }
            DraftProbe::Unreadable { .. } => {
                return Err(RestoreError::Io("磁盘上的草稿读不了，未恢复（避免覆盖它）".into()));
            }
            DraftProbe::Corrupt { sha: h, .. } | DraftProbe::Newer { sha: h, .. } => !self.has_pending_sha(&id, &h),
        };
        let protected_disk = if need_disk {
            Some(
                self.archive_session(&id, "disk-before-restore")
                    .map_err(|e| RestoreError::Io(format!("无法先保全磁盘上的草稿（{e}），未恢复")))?
                    .ok_or_else(|| RestoreError::Io("磁盘草稿在保全时消失，未恢复".into()))?,
            )
        } else {
            None
        };
        // 2) 内存里的当前编辑：有未保存内容或撤销记录 → 另存（同内容已有副本则不重复）
        let mem_sha = sha(current.project().to_json_pretty().as_bytes());
        let saved_current = if protect && !self.has_pending_sha(&id, &mem_sha) {
            match self.archive_project_with(current.project(), "before-restore", current_base) {
                Ok(p) => Some(p),
                Err(e) => {
                    if let Some(d) = &protected_disk {
                        self.unarchive(d);
                    }
                    return Err(RestoreError::Io(format!("无法先保存当前编辑（{e}），未恢复")));
                }
            }
        } else {
            None
        };
        // 3) 写入 B；失败 → 撤回 1、2，文件与内存保持原样
        let rollback = |reason: String| {
            if let Some(c) = &saved_current {
                self.remove_pending(&c.key);
            }
            if let Some(d) = &protected_disk {
                self.unarchive(d);
            }
            RestoreError::Io(reason)
        };
        if self.fail_session_write {
            return Err(rollback("写入草稿失败（测试注入），当前编辑保持不变".into()));
        }
        let session_sha = match self.write_session(&b) {
            Ok(h) => h,
            Err(e) => return Err(rollback(format!("写入草稿失败（{e}），当前编辑保持不变"))),
        };
        if consume {
            self.remove_pending(key);
        }
        Ok(Restored { project: b, saved_current, session_sha, protected_disk })
    }

    /// 同一工程是否已有内容相同的待恢复副本（按内容去重，不看时间）
    pub fn has_pending_sha(&self, project_id: &str, h: &str) -> bool {
        self.list_pending().iter().any(|p| p.project_id == project_id && p.sha256 == h)
    }

    /// 把刚归档的会话草稿放回原处（恢复失败时回滚）
    fn unarchive(&self, p: &Pending) {
        let dst = self.session_path(&p.project_id);
        if !dst.exists() && std::fs::rename(&p.path, &dst).is_ok() {
            let _ = std::fs::remove_file(self.pending_dir().join(format!("{}.json", p.key)));
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RestoreError {
    Stale,
    Io(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vmdraft-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn s2_later_then_edit_save_keeps_pending_draft() {
        let d = dir("later");
        let store = DraftStore::new(d.join(".autosave"));
        let a: ProjectV1 = ProjectV1::from_json(SAMPLE).unwrap(); // 原件 A
        let mut b = a.clone();
        b.name = Some("草稿 B".into());
        b.timeline.truncate(2);
        let b_sha = store.write_session(&b).unwrap(); // 上次崩溃前留下的较新草稿 B
                                                      // 打开 A 发现 B → 先归档
        let pend = store.archive_session(&a.id, "autosave").unwrap().unwrap();
        assert_eq!(pend.sha256, b_sha);
        assert!(!store.session_path(&a.id).exists());
        // 稍后处理 → 继续编辑为 C：自动保存写会话草稿
        let mut c = a.clone();
        c.name = Some("C".into());
        let c_sha = store.write_session(&c).unwrap();
        // 手动保存成功 → 只清本会话写的那份
        assert!(store.clear_session(&a.id, Some(&c_sha)));
        // B 仍可恢复且内容一致
        let back = store.load_pending(&pend.key).unwrap();
        assert_eq!(back, b);
        // 强退后重开：列表里仍有 B
        let again = DraftStore::new(d.join(".autosave"));
        assert_eq!(again.list_pending().len(), 1);
    }

    #[test]
    fn s2_stale_owner_cannot_clear_newer_draft() {
        let d = dir("owner");
        let store = DraftStore::new(d.join(".autosave"));
        let a: ProjectV1 = ProjectV1::from_json(SAMPLE).unwrap();
        let old_sha = store.write_session(&a).unwrap();
        let mut newer = a.clone();
        newer.name = Some("新".into());
        store.write_session(&newer).unwrap(); // 另一会话/之后写入
        assert!(!store.clear_session(&a.id, Some(&old_sha)), "旧代次不能清理新草稿");
        assert!(store.session_path(&a.id).exists());
        assert!(!store.clear_session(&a.id, None));
    }

    #[test]
    fn s2_two_pendings_corrupt_and_explicit_discard() {
        let d = dir("two");
        let store = DraftStore::new(d.join(".autosave"));
        let a: ProjectV1 = ProjectV1::from_json(SAMPLE).unwrap();
        store.write_session(&a).unwrap();
        let p1 = store.archive_session(&a.id, "autosave").unwrap().unwrap();
        let mut b = a.clone();
        b.name = Some("第二份".into());
        store.write_session(&b).unwrap();
        let p2 = store.archive_session(&a.id, "autosave").unwrap().unwrap();
        assert_ne!(p1.key, p2.key);
        assert_eq!(store.list_pending().len(), 2);
        // 损坏：内容被改 → 拒绝读取且不删除
        std::fs::write(&p2.path, b"{broken").unwrap();
        assert!(store.load_pending(&p2.key).is_err());
        assert!(Path::new(&p2.path).exists());
        // 明确放弃第一份：只删它
        assert!(store.remove_pending(&p1.key));
        let left = store.list_pending();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].key, p2.key);
    }

    #[test]
    fn s2_archive_failure_keeps_original() {
        let d = dir("fail");
        let mut store = DraftStore::new(d.join(".autosave"));
        let a: ProjectV1 = ProjectV1::from_json(SAMPLE).unwrap();
        let s = store.write_session(&a).unwrap();
        store.fail_archive = true;
        let r = store.archive_session(&a.id, "autosave");
        assert!(r.is_err());
        assert_eq!(sha(&std::fs::read(store.session_path(&a.id)).unwrap()), s, "归档失败时原草稿原样保留");
        assert!(store.list_pending().is_empty());
    }

    // ---------------- T1：恢复旧草稿前保护当前编辑（真实临时目录与文件）
    use vm_core::edit::{Edit, EditSession};

    /// A 原件 3 段；B 草稿：顺序 3,1 且 seg-1 入点改动；C 当前编辑：移除 seg-2 并改 seg-3 出点。三者内容互不相同。
    fn abc() -> (ProjectV1, ProjectV1, EditSession) {
        let a: ProjectV1 = ProjectV1::from_json(SAMPLE).unwrap();
        let mut sb = EditSession::new(a.clone());
        sb.apply(1, &Edit::Remove { segment_id: "seg-2".into() }).unwrap();
        sb.apply(2, &Edit::Move { segment_id: "seg-3".into(), to_index: 0 }).unwrap();
        sb.apply(3, &Edit::SetRange { segment_id: "seg-1".into(), in_pts: 810000, out_pts: 1620000 }).unwrap();
        let b = sb.project().clone();
        let mut c = EditSession::new(a.clone());
        c.apply(1, &Edit::Remove { segment_id: "seg-2".into() }).unwrap();
        c.apply(2, &Edit::SetRange { segment_id: "seg-3".into(), in_pts: 1260000, out_pts: 1800000 }).unwrap();
        assert!(a != b && b != *c.project() && a != *c.project());
        (a, b, c)
    }

    fn files(d: &Path) -> Vec<(String, String)> {
        let mut v = Vec::new();
        let mut stack = vec![d.to_path_buf()];
        while let Some(x) = stack.pop() {
            for e in std::fs::read_dir(&x).unwrap().flatten() {
                if e.path().is_dir() {
                    stack.push(e.path());
                } else {
                    v.push((e.path().strip_prefix(d).unwrap().to_string_lossy().to_string(), sha(&std::fs::read(e.path()).unwrap())));
                }
            }
        }
        v.sort();
        v
    }

    #[test]
    fn t1_restore_same_id_dirty() {
        let d = dir("t1dirty");
        let store = DraftStore::new(d.join(".autosave"));
        let (a, b, mut c) = abc();
        // 上次留下 B → 打开 A 时归档
        store.write_session(&b).unwrap();
        let pb = store.archive_session(&a.id, "autosave").unwrap().unwrap();
        // 稍后处理，继续编辑成 C（已自动保存）
        let c_sha = store.write_session(c.project()).unwrap();
        // 版本号不对（界面看到的是旧版本）→ 拒绝且不写任何文件
        let before = files(&d);
        assert_eq!(store.restore_pending(&c, c.revision() - 1, true, &pb.key, None).unwrap_err(), RestoreError::Stale);
        assert_eq!(files(&d), before);
        // 恢复 B：先把 C 另存为独立待处理副本，再写 B
        let r = store.restore_pending(&c, c.revision(), true, &pb.key, None).unwrap();
        assert_eq!(r.project, b);
        let saved_c = r.saved_current.clone().expect("C 必须先另存");
        assert_eq!(saved_c.source, "before-restore");
        // 模拟关闭并重启：重新读盘
        let again = DraftStore::new(d.join(".autosave"));
        match again.probe_session(&a.id) {
            DraftProbe::Readable { project, sha: h, .. } => {
                assert_eq!(project, b);
                assert_eq!(h, r.session_sha);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(again.load_pending(&saved_c.key).unwrap(), *c.project(), "C 可找回且逐项一致");
        assert!(again.find_pending(&pb.key).is_none(), "B 已消费");
        assert_ne!(c_sha, r.session_sha);
        // 两次连点：第二次找不到 B，不改任何文件
        let before = files(&d);
        assert!(store.restore_pending(&c, c.revision(), true, &pb.key, None).is_err());
        assert_eq!(files(&d), before);
        // 反向选择：再从 C 的副本恢复回 C（当前是 B 的新会话，无撤销记录 → 不需另存）
        let sess_b = EditSession::new(b.clone());
        let back = store.restore_pending(&sess_b, sess_b.revision(), false, &saved_c.key, None).unwrap();
        assert_eq!(back.project, *c.project());
        assert!(back.saved_current.is_none());
        let _ = &mut c;
    }

    #[test]
    fn t1_restart_pick_older_pending() {
        // 崩溃重启：会话草稿 C 未清，还有一份更早的待处理 B；用户先选 B
        let d = dir("t1restart");
        let store = DraftStore::new(d.join(".autosave"));
        let (a, b, c) = abc();
        store.write_session(&b).unwrap();
        let pb = store.archive_session(&a.id, "autosave").unwrap().unwrap();
        store.write_session(c.project()).unwrap();
        // 重启后打开 A：会话草稿 C 也要先归档保护（不论修改时间）
        let s2 = DraftStore::new(d.join(".autosave"));
        assert!(matches!(s2.probe_session(&a.id), DraftProbe::Readable { .. }));
        let pc = s2.archive_session(&a.id, "autosave").unwrap().unwrap();
        assert_eq!(s2.list_pending().len(), 2);
        // 选 B（当前是刚打开的 A，无修改）
        let sa = EditSession::new(a.clone());
        let r = s2.restore_pending(&sa, 1, false, &pb.key, None).unwrap();
        assert_eq!(r.project, b);
        // C 仍在恢复列表且一致
        assert_eq!(s2.load_pending(&pc.key).unwrap(), *c.project());
        // 取消：只读列表不写文件
        let before = files(&d);
        let _ = s2.list_pending();
        let _ = s2.find_pending(&pc.key);
        assert_eq!(files(&d), before);
    }

    #[test]
    fn t1_unreadable_session_preserved() {
        let d = dir("t1bad");
        let store = DraftStore::new(d.join(".autosave"));
        let (a, _b, _c) = abc();
        std::fs::create_dir_all(&store.root).unwrap();
        // 损坏 JSON
        let raw = b"{\"version\": 1, \"id\": \"broken";
        std::fs::write(store.session_path(&a.id), raw).unwrap();
        assert!(matches!(store.probe_session(&a.id), DraftProbe::Corrupt { .. }));
        let p = store.archive_session(&a.id, "unreadable").unwrap().unwrap();
        assert_eq!(std::fs::read(&p.path).unwrap(), raw.to_vec(), "原始字节保留");
        assert!(store.load_pending(&p.key).is_err(), "不可解析，但不删除");
        assert!(Path::new(&p.path).exists());
        // 未来格式
        let mut fut: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
        fut["version"] = serde_json::json!(99);
        let fb = serde_json::to_vec(&fut).unwrap();
        std::fs::write(store.session_path(&a.id), &fb).unwrap();
        assert!(matches!(store.probe_session(&a.id), DraftProbe::Newer { version: 99, .. }));
        let p2 = store.archive_session(&a.id, "newer").unwrap().unwrap();
        assert_eq!(std::fs::read(&p2.path).unwrap(), fb);
        // 不存在
        assert!(matches!(store.probe_session(&a.id), DraftProbe::None));
    }

    #[test]
    fn t1_archive_failure_rollback() {
        let d = dir("t1fail");
        let mut store = DraftStore::new(d.join(".autosave"));
        let (a, b, c) = abc();
        store.write_session(&b).unwrap();
        let pb = store.archive_session(&a.id, "autosave").unwrap().unwrap();
        store.write_session(c.project()).unwrap();
        let before = files(&d);
        // 另存当前失败 → 不恢复，文件不变
        store.fail_archive = true;
        assert!(matches!(store.restore_pending(&c, c.revision(), true, &pb.key, None), Err(RestoreError::Io(_))));
        assert_eq!(files(&d), before);
        // 写会话草稿失败（磁盘满等）→ 刚另存的 C 副本撤回，B 仍在，会话草稿仍是 C
        store.fail_archive = false;
        store.fail_session_write = true;
        assert!(matches!(store.restore_pending(&c, c.revision(), true, &pb.key, None), Err(RestoreError::Io(_))));
        assert_eq!(files(&d), before);
        assert_eq!(store.load_pending(&pb.key).unwrap(), b);
        match store.probe_session(&a.id) {
            DraftProbe::Readable { project, .. } => assert_eq!(project, *c.project()),
            other => panic!("{other:?}"),
        }
        // 撤销记录仍在调用方手里（未替换会话）
        assert!(c.can_undo());
    }
}
