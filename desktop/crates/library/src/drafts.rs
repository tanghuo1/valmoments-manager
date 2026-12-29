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
}

pub struct DraftStore {
    pub root: PathBuf,
    /// 测试注入：归档失败（应用里由环境变量 VM_FAIL_ARCHIVE 打开）
    pub fail_archive: bool,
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
        DraftStore { root: root.into(), fail_archive: std::env::var_os("VM_FAIL_ARCHIVE").is_some() }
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
            Ok(b) if sha(&b) == owned => std::fs::remove_file(&p).is_ok(),
            _ => false,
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
        };
        if let Err(e) = write_atomic(&dir.join(format!("{key}.json")), serde_json::to_string_pretty(&meta).unwrap().as_bytes()) {
            // 元数据写不了：把草稿移回原处，保持原状
            let _ = std::fs::rename(&dst, &src);
            return Err(e);
        }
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
}
