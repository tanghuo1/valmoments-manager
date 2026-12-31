//! 重连目标：把用户选中的单个文件对齐到素材库（不扫描它所在的目录）。
//!
//! - 库里有这个路径的记录，且磁盘身份与记录一致 → 用库里的 ID 与版本；
//! - 库里有记录但磁盘上已是另一个文件，或内容已变 → 先返回 `Stale`，用户确认后才建立正确的版本
//!   （换片：原记录移出该路径、新文件另起 ID；同一文件内容变化：版本 +1、探测与缓存作废）；
//! - 库里没有 → 只登记这一个文件（不属于任何素材目录），返回新 ID。
//!
//! 读不到文件（权限、离线）返回 `Unreadable`，不写数据库。

use crate::identity::{self, Mismatch};
use crate::paths::{content_sig, file_identity, file_name, path_key};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use vm_core::SourceIdent;

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub clip_id: String,
    pub media_version: u32,
    pub ident: Option<SourceIdent>,
    /// 本次新登记的记录
    pub registered: bool,
    /// 确认换片时被移出该路径的原记录
    pub superseded: Option<String>,
}

/// 一次确认针对的具体对象：库里的哪条记录（ID + 版本 + 路径键）、磁盘上的哪个候选文件（完整身份 + 完整内容摘要）。
/// 用户看到差异后确认的是「这一个候选」；确认到提交之间文件再变（换成 C、同大小同时间改内容——包括采样区以外的改写、换盘），
/// 或记录版本变了，确认作废，重新返回 `Stale` 与新的确认对象。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Confirm {
    pub clip_id: String,
    pub media_version: u32,
    pub path_key: String,
    pub candidate: SourceIdent,
    /// replaced = 换成了另一个文件；changed = 同一文件内容有变化；current = 确认之后库里已登记了磁盘上的当前文件
    pub kind: String,
    /// 第七轮 W5：候选文件的完整内容摘要（SHA-256）。快速指纹只采样 64 KiB，采样区以外的改写只有它能发现
    #[serde(default)]
    pub content_sha256: Option<String>,
}

impl Confirm {
    /// 除完整摘要外是否指向同一记录与同一候选
    fn same_target(&self, o: &Confirm) -> bool {
        self.clip_id == o.clip_id
            && self.media_version == o.media_version
            && self.path_key == o.path_key
            && self.candidate == o.candidate
            && self.kind == o.kind
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TargetError {
    Unreadable(String),
    /// 库里同路径记录的不是磁盘上的这个文件（或内容已变），需要用户确认 `confirm` 这一个候选
    Stale {
        clip_id: String,
        reason: String,
        confirm: Box<Confirm>,
    },
    Db(String),
    /// 第七轮 W4：数据库提交失败且连接无法确认回到干净状态——调用方必须隔离这条连接
    DbUnsettled(String),
}

impl From<rusqlite::Error> for TargetError {
    fn from(e: rusqlite::Error) -> Self {
        TargetError::Db(e.to_string())
    }
}

fn db(e: rusqlite::Error) -> TargetError {
    TargetError::Db(e.to_string())
}

/// 解析重连目标。`confirm` 必须是之前 `Stale` 返回的、针对此刻磁盘上同一个候选文件的确认；
/// 没有确认、或确认对象与此刻的候选/记录不一致 → 返回新的 `Stale`，不写库。
/// 所有写入在一个保存点里完成，任何一步失败整体撤销（原记录、路径对应、缓存都保持原样）。
pub fn resolve_target(c: &Connection, path: &str, confirm: Option<&Confirm>) -> Result<Target, TargetError> {
    resolve_target_with(c, path, confirm, |_| Ok(()))
}

/// 同 `resolve_target`，另在同一保存点里执行 `then`（例如工程编辑）。`then` 失败 → 库写入整体撤销。
pub fn resolve_target_with(
    c: &Connection,
    path: &str,
    confirm: Option<&Confirm>,
    then: impl FnOnce(&Target) -> Result<(), TargetError>,
) -> Result<Target, TargetError> {
    resolve_target_ctl(c, path, confirm, &Ctl::default(), then)
}

/// 调用方控制项：完整摘要的取消与进度，以及调用方已在数据库锁之外算好的摘要（身份一致才采用）
#[derive(Default)]
pub struct Ctl<'a> {
    pub digest: Option<identity::DigestCtl<'a>>,
    pub precomputed: Option<(SourceIdent, String)>,
}

/// 库里此路径记录与磁盘不一致、需要用户确认吗（只读，不写库；调用方据此决定是否先在锁外算完整摘要）
pub fn needs_confirm(c: &Connection, path: &str) -> bool {
    let key = path_key(path);
    let row: Option<String> = c
        .query_row("SELECT id FROM clips WHERE path_key=?1 AND superseded_by IS NULL", params![key], |r| r.get(0))
        .optional()
        .ok()
        .flatten();
    match row.and_then(|id| identity::from_db(c, &id)) {
        Some(rec) => identity::check(&rec, Path::new(path)).is_err(),
        None => false,
    }
}

/// 此刻磁盘候选与库记录对应的确认对象（只读）：凭据失效（过期、用过、换了候选、库记录已变）时，
/// 调用方用它重新询问用户，而不是把失效的确认当成「不需要确认」继续执行。
pub fn current_confirm(c: &Connection, path: &str, ctl: &Ctl) -> Result<Confirm, TargetError> {
    let p = Path::new(path);
    let now = identity::capture(p).ok_or_else(|| TargetError::Unreadable("不是可读的文件".into()))?;
    let key = path_key(path);
    let digest = digest_of(p, &now, ctl)?;
    let row: Option<(String, i64)> = c
        .query_row("SELECT id, media_version FROM clips WHERE path_key=?1 AND superseded_by IS NULL", params![key], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
        .map_err(db)?;
    Ok(match row {
        Some((id, ver)) => {
            let kind = match identity::from_db(c, &id).map(|r| identity::check(&r, p)) {
                Some(Err(Mismatch::Changing(_))) => "changed",
                Some(Err(_)) => "replaced",
                _ => "current",
            };
            Confirm {
                clip_id: id,
                media_version: ver as u32,
                path_key: key,
                candidate: now,
                kind: kind.into(),
                content_sha256: Some(digest),
            }
        }
        None => Confirm {
            clip_id: String::new(),
            media_version: 0,
            path_key: key,
            candidate: now,
            kind: "new".into(),
            content_sha256: Some(digest),
        },
    })
}

fn digest_of(p: &Path, now: &SourceIdent, ctl: &Ctl) -> Result<String, TargetError> {
    if let Some((id, h)) = &ctl.precomputed {
        if id == now {
            return Ok(h.clone());
        }
    }
    let (id, h) = identity::full_digest(p, ctl.digest.as_ref().unwrap_or(&identity::DigestCtl::NONE))
        .map_err(|e| TargetError::Unreadable(e.message()))?;
    if &id != now {
        return Err(TargetError::Unreadable(identity::DigestError::Changed.message()));
    }
    Ok(h)
}

/// 完整控制版本：带确认的调用在每个分支（库里已一致、旧行已消失、路径已重新登记、需换片）都核对同一个候选——
/// 相同完整身份、相同完整内容摘要、记录仍是确认时那条（或正是由它让位出来的那条）。不能证明一致就返回新的差异，拒绝无副作用。
pub fn resolve_target_ctl(
    c: &Connection,
    path: &str,
    confirm: Option<&Confirm>,
    ctl: &Ctl,
    then: impl FnOnce(&Target) -> Result<(), TargetError>,
) -> Result<Target, TargetError> {
    let p = Path::new(path);
    if let Err(e) = std::fs::File::open(p) {
        return Err(TargetError::Unreadable(e.to_string()));
    }
    let now = identity::capture(p).ok_or_else(|| TargetError::Unreadable("不是可读的文件".into()))?;
    let key = path_key(path);
    // 带确认：先在保存点之外核对完整内容（大文件不在事务里读）
    let now_digest = match confirm {
        Some(_) => Some(digest_of(p, &now, ctl)?),
        None => None,
    };
    // 提交期间固定候选（Windows 上别人改写、替换会失败）
    let _pin = identity::pin_path(p).map_err(|e| TargetError::Unreadable(e.to_string()))?;
    let name = file_name(path);
    let res = crate::db::with_savepoint_checked(c, "vm_reconnect", || {
        let row: Option<(String, i64)> = c
            .query_row("SELECT id, media_version FROM clips WHERE path_key=?1 AND superseded_by IS NULL", params![key], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(db)?;
        // 带确认但此刻不需要确认（库里已一致 / 记录消失）：确认的候选必须就是磁盘上的这一份，记录必须是确认时那条或由它让位出来的那条
        let confirm_applies_now = |cur_id: Option<&str>| -> Result<bool, TargetError> {
            let Some(cf) = confirm else { return Ok(true) };
            if cf.path_key != key || cf.candidate != now || cf.content_sha256.is_none() || cf.content_sha256 != now_digest {
                return Ok(false);
            }
            let Some(cur) = cur_id else { return Ok(false) };
            if cf.clip_id == cur {
                return Ok(true);
            }
            let sup: Option<String> = c
                .query_row("SELECT superseded_by FROM clips WHERE id=?1", params![cf.clip_id], |r| r.get(0))
                .optional()
                .map_err(db)?
                .flatten();
            Ok(sup.as_deref() == Some(cur))
        };
        let changed_after = |id: String, fresh: Confirm| TargetError::Stale {
            clip_id: id,
            reason: format!("「{name}」在确认之后又变了（或素材库记录已更新），刚才的确认不再适用。请核对新的差异后再确认"),
            confirm: Box::new(fresh),
        };
        let t = match row {
            Some((id, ver)) => {
                let rec = identity::from_db(c, &id);
                let verdict = match &rec {
                    Some(r) => identity::check(r, p),
                    None => Ok(()),
                };
                match verdict {
                    Ok(()) => {
                        if !confirm_applies_now(Some(&id))? {
                            // 例：确认 B 期间另一操作登记了 C——B 的确认不能让工程改用 C
                            let fresh = Confirm {
                                clip_id: id.clone(),
                                media_version: ver as u32,
                                path_key: key.clone(),
                                candidate: now.clone(),
                                kind: "current".into(),
                                content_sha256: Some(match &now_digest {
                                    Some(h) => h.clone(),
                                    None => digest_of(p, &now, ctl)?,
                                }),
                            };
                            return Err(changed_after(id, fresh));
                        }
                        c.execute("UPDATE clips SET status='ok', offline_reason=NULL WHERE id=?1 AND status='offline'", params![id])
                            .map_err(db)?;
                        Target {
                            clip_id: id,
                            media_version: ver as u32,
                            ident: rec.or(Some(now.clone())),
                            registered: false,
                            superseded: None,
                        }
                    }
                    Err(m) => {
                        let kind = if matches!(m, Mismatch::Changing(_)) { "changed" } else { "replaced" };
                        let mut fresh = Confirm {
                            clip_id: id.clone(),
                            media_version: ver as u32,
                            path_key: key.clone(),
                            candidate: now.clone(),
                            kind: kind.into(),
                            content_sha256: None,
                        };
                        match confirm {
                            Some(cf) if cf.same_target(&fresh) && cf.content_sha256.is_some() && cf.content_sha256 == now_digest => {}
                            Some(_) => {
                                fresh.content_sha256 = Some(match &now_digest {
                                    Some(h) => h.clone(),
                                    None => digest_of(p, &now, ctl)?,
                                });
                                return Err(changed_after(id, fresh));
                            }
                            None => {
                                fresh.content_sha256 = Some(digest_of(p, &now, ctl)?);
                                let reason = match m {
                                    Mismatch::Changing(w) => format!("「{name}」在素材库登记后内容有变化（{w}）。确认使用磁盘上的当前内容吗？"),
                                    Mismatch::Replaced(w) => format!(
                                        "素材库里「{name}」记录的是另一个文件（{w}）。确认使用磁盘上的这个文件吗？原记录的收藏与对局信息会留在原记录上"
                                    ),
                                    Mismatch::Offline => format!("「{name}」读不到"),
                                };
                                return Err(TargetError::Stale { clip_id: id, reason, confirm: Box::new(fresh) });
                            }
                        }
                        if kind == "changed" {
                            // 同一个文件内容变了：保留 ID，版本 +1，探测与缓存作废
                            c.execute(
                                "UPDATE clips SET size=?2, mtime_ms=?3, media_version=media_version+1, probe_json=NULL, duration_ms=NULL, status='ok',
                                 offline_reason=NULL, volume_id=?4, file_id=?5, content_sig=?6 WHERE id=?1",
                                params![id, now.size as i64, now.mtime_ms, now.volume_id, now.file_id, now.content_sig],
                            )
                            .map_err(db)?;
                            c.execute("DELETE FROM cache_entries WHERE clip_id=?1", params![id]).map_err(db)?;
                            Target {
                                clip_id: id,
                                media_version: ver as u32 + 1,
                                ident: Some(now.clone()),
                                registered: false,
                                superseded: None,
                            }
                        } else {
                            // 换成了另一个文件：原记录（收藏、对局、引用）移出该路径，新文件另起 ID（不继承原记录的收藏、标签与对局）
                            crate::scan::supersede(c, &id, &key).map_err(db)?;
                            let t = register(c, path, &now)?;
                            c.execute("UPDATE clips SET superseded_by=?2 WHERE id=?1", params![id, t.clip_id]).map_err(db)?;
                            Target { superseded: Some(id), ..t }
                        }
                    }
                }
            }
            None => {
                // 库里没有这个路径（从未登记，或确认时那条记录已消失）：带确认的调用不能把确认挪用到别的登记上
                if let Some(cf) = confirm {
                    if cf.candidate != now || cf.content_sha256.is_none() || cf.content_sha256 != now_digest || cf.path_key != key {
                        let fresh = Confirm {
                            clip_id: String::new(),
                            media_version: 0,
                            path_key: key.clone(),
                            candidate: now.clone(),
                            kind: "new".into(),
                            content_sha256: now_digest.clone(),
                        };
                        return Err(changed_after(String::new(), fresh));
                    }
                }
                register(c, path, &now)?
            }
        };
        // 提交前再核对一次：写库期间候选文件不能变
        if identity::capture(p).as_ref() != Some(&now) {
            return Err(TargetError::Unreadable("文件在登记过程中发生变化，未做任何修改，请重试".into()));
        }
        then(&t)?;
        Ok(t)
    });
    match res {
        Ok(t) => Ok(t),
        Err(crate::db::SavepointError::Inner(e)) => Err(e),
        Err(crate::db::SavepointError::Release { error, cleanup }) => {
            Err(TargetError::Db(format!("{error}{}", cleanup.map(|c| format!("（回滚也失败：{c}）")).unwrap_or_default())))
        }
        Err(crate::db::SavepointError::Unsettled { error, cleanup }) => Err(TargetError::DbUnsettled(format!(
            "{error}{}；数据库连接状态无法确认",
            cleanup.map(|c| format!("（回滚也失败：{c}）")).unwrap_or_default()
        ))),
        Err(crate::db::SavepointError::InnerUnsettled(e, _)) => Err(TargetError::DbUnsettled(format!("{e:?}；数据库连接状态无法确认"))),
    }
}

fn register(c: &Connection, path: &str, now: &SourceIdent) -> Result<Target, TargetError> {
    crate::db::with_savepoint(c, "vm_reconnect_register", || {
        let id = crate::matchsync::register_file(c, path, None, now.size as i64, now.mtime_ms).map_err(db)?;
        let ident = file_identity(Path::new(path));
        c.execute(
            "UPDATE clips SET volume_id=?2, file_id=?3, status='ok', offline_reason=NULL, name_kills=?4, content_sig=?5 WHERE id=?1",
            params![
                id,
                ident.as_ref().map(|x| &x.0),
                ident.as_ref().map(|x| &x.1),
                crate::scan::kills_from_name(&file_name(path)),
                content_sig(Path::new(path))
            ],
        )
        .map_err(db)?;
        let ver: i64 = c.query_row("SELECT media_version FROM clips WHERE id=?1", params![id], |r| r.get(0)).map_err(db)?;
        Ok(Target { clip_id: id, media_version: ver as u32, ident: Some(now.clone()), registered: true, superseded: None })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(tag: &str) -> (std::path::PathBuf, Connection) {
        let d = std::env::temp_dir().join(format!("vmrecon-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::create_dir_all(d.join("outside")).unwrap();
        let c = crate::db::open(&d.join("t.sqlite")).unwrap();
        (d, c)
    }

    fn bytes(tag: u8, n: usize) -> Vec<u8> {
        (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(tag)).collect()
    }

    #[test]
    fn t3_reconnect_unindexed_file() {
        let (d, c) = setup("unidx");
        // 正对照：已入库目标
        let lib = d.join("lib").join("a.mp4");
        std::fs::write(&lib, bytes(1, 300_000)).unwrap();
        let src = crate::scan::add_source(&c, &d.join("lib").to_string_lossy(), "game", "user").unwrap();
        crate::scan::scan_source(&c, &src, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let known: String = c.query_row("SELECT id FROM clips WHERE file_name='a.mp4'", [], |r| r.get(0)).unwrap();
        let t = resolve_target(&c, &lib.to_string_lossy(), None).unwrap();
        assert_eq!(t.clip_id, known);
        assert!(!t.registered);
        // 未扫描目录里的单个文件：只登记它，不扫描兄弟文件
        let out = d.join("outside").join("b.mp4");
        std::fs::write(&out, bytes(2, 300_000)).unwrap();
        std::fs::write(d.join("outside").join("sibling.mp4"), bytes(3, 1000)).unwrap();
        let before: i64 = c.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0)).unwrap();
        let t = resolve_target(&c, &out.to_string_lossy(), None).unwrap();
        assert!(t.registered && !t.clip_id.is_empty());
        let after: i64 = c.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0)).unwrap();
        assert_eq!(after, before + 1, "只登记选中的文件");
        let (path, status, src_id): (String, String, Option<String>) = c
            .query_row("SELECT path, status, source_id FROM clips WHERE id=?1", params![t.clip_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(path, out.to_string_lossy());
        assert_eq!(status, "ok");
        assert!(src_id.is_none());
        // 再次选同一文件 → 用同一条记录
        assert_eq!(resolve_target(&c, &out.to_string_lossy(), None).unwrap().clip_id, t.clip_id);
        // 读不到（不存在）→ 不写库
        assert!(matches!(resolve_target(&c, &d.join("outside/none.mp4").to_string_lossy(), None), Err(TargetError::Unreadable(_))));
        assert_eq!(c.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get::<_, i64>(0)).unwrap(), after);
    }

    #[test]
    fn t3_same_path_stale_library() {
        let (d, c) = setup("stale");
        let f = d.join("lib").join("a.mp4");
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        let src = crate::scan::add_source(&c, &d.join("lib").to_string_lossy(), "game", "user").unwrap();
        crate::scan::scan_source(&c, &src, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let old: String = c.query_row("SELECT id FROM clips WHERE file_name='a.mp4'", [], |r| r.get(0)).unwrap();
        // 同名换片，未重新扫描
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, bytes(9, 300_000)).unwrap();
        // 接口升级（第六轮 V3）：旧断言「传 true 即确认」→ 新断言「传回 Stale 给出的、针对这个候选的确认对象」
        let cf = match resolve_target(&c, &f.to_string_lossy(), None) {
            Err(TargetError::Stale { clip_id, confirm, .. }) => {
                assert_eq!(clip_id, old);
                confirm
            }
            other => panic!("应要求确认：{other:?}"),
        };
        // 未确认：库不变
        let n: i64 = c.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        // 确认后：原记录移出该路径，新文件另起 ID，身份与磁盘一致
        let t = resolve_target(&c, &f.to_string_lossy(), Some(&cf)).unwrap();
        assert_ne!(t.clip_id, old);
        assert_eq!(t.superseded.as_deref(), Some(old.as_str()));
        assert!(identity::check(&identity::from_db(&c, &t.clip_id).unwrap(), &f).is_ok());
        let st: String = c.query_row("SELECT status FROM clips WHERE id=?1", params![old], |r| r.get(0)).unwrap();
        assert_eq!(st, "offline");
    }

    #[test]
    fn t3_reconnect_persist_undo() {
        use vm_core::edit::{rescale_range, Edit, EditSession, RangeFix};
        use vm_core::{ProjectV1, Rational};
        let (d, c) = setup("persist");
        let mut p = ProjectV1::from_json(include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json")).unwrap();
        // 原素材 a：1/90000；片段 seg-1 设为 [1,2) 秒
        p.timeline[0].in_pts = 90_000;
        p.timeline[0].out_pts = 180_000;
        let old = p.media("a").unwrap().clone();
        let mut sess = EditSession::new(p);
        // 新文件在未扫描目录：时间基 1/30000、起点 1001（非零），时长覆盖
        let f = d.join("outside").join("a-new.mp4");
        std::fs::write(&f, bytes(5, 300_000)).unwrap();
        let t = resolve_target(&c, &f.to_string_lossy(), None).unwrap();
        let mut m = old.clone();
        m.path = f.to_string_lossy().to_string();
        m.time_base = Rational::new(1, 30000).unwrap();
        m.start_pts = 1001;
        m.duration_pts = 30000 * 40;
        m.clip_id = Some(t.clip_id.clone());
        m.media_version = Some(t.media_version);
        m.ident = t.ident.clone();
        let ranges: Vec<RangeFix> = sess
            .project()
            .timeline
            .iter()
            .filter(|s| s.media_id == "a")
            .map(|s| {
                let (a, b) = rescale_range(&old, &m, s.in_pts, s.out_pts).unwrap();
                RangeFix { segment_id: s.id.clone(), in_pts: a, out_pts: b }
            })
            .collect();
        sess.apply(1, &Edit::Reconnect { media: m.clone(), ranges }).unwrap();
        let s1 = &sess.project().timeline[0];
        // [1,2) 秒 → 新文件起点 + 1 秒 = 1001 + 30000，偏差不超过一个源帧（60 fps = 500 刻度）
        assert!((s1.in_pts - (1001 + 30_000)).abs() <= 500, "{}", s1.in_pts);
        assert!((s1.out_pts - (1001 + 60_000)).abs() <= 500, "{}", s1.out_pts);
        // 保存重开：素材 ID、版本、身份与片段时间都在
        let back = ProjectV1::from_json(&sess.project().to_json_pretty()).unwrap();
        assert_eq!(back, *sess.project());
        assert_eq!(back.media("a").unwrap().clip_id.as_deref(), Some(t.clip_id.as_str()));
        // 数据库记录指向同一个文件
        let path: String = c.query_row("SELECT path FROM clips WHERE id=?1", params![t.clip_id], |r| r.get(0)).unwrap();
        assert_eq!(path, f.to_string_lossy());
        // 一次撤销回到原引用
        sess.undo(2).unwrap();
        assert_eq!(sess.project().media("a").unwrap(), &old);
        assert_eq!((sess.project().timeline[0].in_pts, sess.project().timeline[0].out_pts), (90_000, 180_000));
    }

    // ---------------- 第六轮 V2 / V3（审核包 reconnect-extra.rs 两例按新接口迁移：
    // 旧调用 resolve_target(.., true) → 新调用传回 Stale 给出的确认对象；断言不变）
    fn dump(c: &Connection) -> Vec<String> {
        let mut st = c.prepare("SELECT id, path, path_key, status, IFNULL(superseded_by,''), media_version, size, IFNULL(content_sig,'') FROM clips ORDER BY id").unwrap();
        let mut v: Vec<String> = st
            .query_map([], |r| {
                Ok(format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?
                ))
            })
            .unwrap()
            .flatten()
            .collect();
        let mut an = c.prepare("SELECT clip_id, favorite FROM annotations ORDER BY clip_id").unwrap();
        v.extend(an.query_map([], |r| Ok(format!("ann:{}:{}", r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).unwrap().flatten());
        let mut ce = c.prepare("SELECT clip_id, kind FROM cache_entries ORDER BY clip_id, kind").unwrap();
        v.extend(ce.query_map([], |r| Ok(format!("cache:{}:{}", r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap().flatten());
        v
    }

    fn stale_cf(c: &Connection, path: &str) -> Confirm {
        match resolve_target(c, path, None) {
            Err(TargetError::Stale { confirm, .. }) => *confirm,
            other => panic!("应要求确认：{other:?}"),
        }
    }

    #[test]
    fn review5_reconnect_register_failure_must_roll_back() {
        let (d, c) = setup("review5-rollback");
        let f = d.join("lib").join("a.mp4");
        let path = f.to_string_lossy();
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        let old = resolve_target(&c, &path, None).unwrap().clip_id;
        let snapshot = || -> (String, String, Option<String>, i64) {
            c.query_row("SELECT path_key, status, superseded_by, (SELECT COUNT(*) FROM clips) FROM clips WHERE id=?1", params![&old], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap()
        };
        let before = snapshot();
        std::fs::rename(&f, d.join("original.mp4")).unwrap();
        std::fs::write(&f, bytes(9, 300_000)).unwrap();
        let cf = stale_cf(&c, &path);
        assert_eq!(snapshot(), before, "未确认不得改库");
        c.execute_batch(
            "CREATE TEMP TRIGGER review5_interrupt BEFORE INSERT ON clips BEGIN SELECT RAISE(ABORT, 'review5_insert_failure'); END;",
        )
        .unwrap();
        let result = resolve_target(&c, &path, Some(&cf));
        assert!(
            matches!(&result, Err(TargetError::Db(e)) if e.contains("review5_insert_failure")),
            "未命中预定的登记失败点，实际 {result:?}"
        );
        assert_eq!(snapshot(), before, "新记录插入失败后原记录必须不变，实际返回 {result:?}");
    }

    #[test]
    fn review5_reconnect_confirmation_must_not_authorize_another_file() {
        let (d, c) = setup("review5-reconfirm");
        let f = d.join("lib").join("a.mp4");
        let path = f.to_string_lossy();
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        let old = resolve_target(&c, &path, None).unwrap().clip_id;
        std::fs::rename(&f, d.join("original.mp4")).unwrap();
        std::fs::write(&f, bytes(9, 300_000)).unwrap();
        let shown_b = identity::capture(&f).unwrap();
        let cf_b = stale_cf(&c, &path);
        assert_eq!(cf_b.candidate, shown_b);
        std::fs::rename(&f, d.join("shown-b.mp4")).unwrap();
        std::fs::write(&f, bytes(33, 300_000)).unwrap();
        let result = resolve_target(&c, &path, Some(&cf_b));
        let state: (String, Option<String>, i64) = c
            .query_row("SELECT status, superseded_by, (SELECT COUNT(*) FROM clips) FROM clips WHERE id=?1", params![&old], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert!(
            matches!(&result, Err(TargetError::Stale { .. })) && state.1.is_none() && state.2 == 1,
            "B 的确认不能授权 C：{state:?} {result:?}"
        );
    }

    #[test]
    fn v2_every_failure_point_rolls_back_and_retry_is_clean() {
        // 失败点：旧行让位（UPDATE path_key）、新行插入、关联回填（superseded_by）、缓存作废、调用方后续步骤（工程编辑）
        let points = [
            ("old_row", "BEFORE UPDATE OF path_key ON clips"),
            ("insert", "BEFORE INSERT ON clips"),
            ("backfill", "BEFORE UPDATE OF superseded_by ON clips"),
            ("cache", "BEFORE DELETE ON cache_entries"),
            ("then", ""),
        ];
        for (name, when) in points {
            let (d, c) = setup(&format!("v2-{name}"));
            let f = d.join("lib").join("a.mp4");
            let path = f.to_string_lossy().to_string();
            std::fs::write(&f, bytes(1, 300_000)).unwrap();
            let old = resolve_target(&c, &path, None).unwrap().clip_id;
            c.execute(
                "INSERT INTO cache_entries(key, kind, path, bytes, clip_id, last_used_ms) VALUES('k-'||?1,'thumb','t',1,?1,1)",
                params![old],
            )
            .unwrap();
            c.execute("INSERT INTO annotations(clip_id, favorite, updated_ms) VALUES(?1, 1, 1)", params![old]).unwrap();
            std::fs::remove_file(&f).unwrap();
            std::fs::write(&f, bytes(9, 300_000)).unwrap();
            let cf = stale_cf(&c, &path);
            let before = dump(&c);
            if !when.is_empty() {
                c.execute_batch(&format!("CREATE TEMP TRIGGER v2_fail {when} BEGIN SELECT RAISE(ABORT, 'v2_{name}'); END;")).unwrap();
            }
            let r =
                resolve_target_with(
                    &c,
                    &path,
                    Some(&cf),
                    |_| if when.is_empty() { Err(TargetError::Db("v2_then".into())) } else { Ok(()) },
                );
            assert!(matches!(&r, Err(TargetError::Db(e)) if e.contains(&format!("v2_{name}"))), "{name}: {r:?}");
            assert_eq!(dump(&c), before, "{name}：失败后库（含缓存）必须与之前完全一致");
            // 重开数据库再核对
            drop(c);
            let c = crate::db::open(&d.join("t.sqlite")).unwrap();
            assert_eq!(dump(&c), before, "{name}：重开后一致");
            // 解除故障后重试：只新增一条正确目标，原记录让位并指向它；新记录不继承收藏
            let t = resolve_target(&c, &path, Some(&cf)).unwrap();
            let n: i64 = c.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0)).unwrap();
            assert_eq!(n, 2, "{name}");
            let (sup, fav_old): (Option<String>, i64) = c
                .query_row(
                    "SELECT superseded_by, (SELECT IFNULL(MAX(favorite),0) FROM annotations WHERE clip_id=clips.id) FROM clips WHERE id=?1",
                    params![old],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(sup.as_deref(), Some(t.clip_id.as_str()));
            assert_eq!(fav_old, 1);
            let fav_new: i64 =
                c.query_row("SELECT IFNULL(MAX(favorite),0) FROM annotations WHERE clip_id=?1", params![t.clip_id], |r| r.get(0)).unwrap();
            assert_eq!(fav_new, 0, "新素材不继承收藏");
            assert!(identity::check(&identity::from_db(&c, &t.clip_id).unwrap(), &f).is_ok());
            // 同一确认再用一次（重放）：此刻库里该路径就是新记录且一致 → 不再新增
            let again = resolve_target(&c, &path, Some(&cf)).unwrap();
            assert_eq!(again.clip_id, t.clip_id);
            let n2: i64 = c.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0)).unwrap();
            assert_eq!(n2, 2);
        }
    }

    #[test]
    fn v3_confirmation_is_bound_to_one_candidate() {
        let (d, c) = setup("v3");
        let f = d.join("lib").join("a.mp4");
        let g = d.join("lib").join("b.mp4");
        let path = f.to_string_lossy().to_string();
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        std::fs::write(&g, bytes(2, 300_000)).unwrap();
        let old = resolve_target(&c, &path, None).unwrap().clip_id;
        resolve_target(&c, &g.to_string_lossy(), None).unwrap();
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, bytes(9, 300_000)).unwrap();
        let cf = stale_cf(&c, &path);
        let before = dump(&c);
        // 同大小、同修改时间，只改内容：确认作废
        let mt = std::fs::metadata(&f).unwrap().modified().unwrap();
        let mut body = bytes(9, 300_000);
        body[100_000] ^= 0xff; // 落在内容签名采样区（64～128 KiB）内
        std::fs::write(&f, &body).unwrap();
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(mt).unwrap();
        assert!(matches!(resolve_target(&c, &path, Some(&cf)), Err(TargetError::Stale { .. })));
        assert_eq!(dump(&c), before);
        // 跨素材：a 的确认用在 b 的路径上 → 不适用
        std::fs::remove_file(&g).unwrap();
        std::fs::write(&g, bytes(7, 300_000)).unwrap();
        let cf_now = stale_cf(&c, &path);
        assert!(matches!(resolve_target(&c, &g.to_string_lossy(), Some(&cf_now)), Err(TargetError::Stale { .. })));
        assert_eq!(dump(&c), before);
        // 取消（不再调用）：库不变；合法确认一次成功
        let t = resolve_target(&c, &path, Some(&cf_now)).unwrap();
        assert_eq!(t.superseded.as_deref(), Some(old.as_str()));
        assert!(identity::check(t.ident.as_ref().unwrap(), &f).is_ok());
    }

    #[test]
    fn v2_scan_replace_rolls_back_as_a_unit() {
        let (d, c) = setup("v2scan");
        let f = d.join("lib").join("a.mp4");
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        let src = crate::scan::add_source(&c, &d.join("lib").to_string_lossy(), "game", "user").unwrap();
        crate::scan::scan_source(&c, &src, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, bytes(9, 300_000)).unwrap();
        let before = dump(&c);
        c.execute_batch("CREATE TEMP TRIGGER v2_scan BEFORE UPDATE OF superseded_by ON clips BEGIN SELECT RAISE(ABORT, 'v2_scan'); END;")
            .unwrap();
        assert!(crate::scan::scan_source(&c, &src, &std::sync::atomic::AtomicBool::new(false)).is_err());
        let after: Vec<String> = dump(&c);
        // 扫描代次等其他列可能前进，但 clips 的路径/状态/关联行与缓存必须与之前一致
        assert_eq!(after.len(), before.len());
        assert_eq!(after, before);
        c.execute_batch("DROP TRIGGER v2_scan").unwrap();
        crate::scan::scan_source(&c, &src, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM clips WHERE superseded_by IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    // ---------------- 第六轮审核包 repro/w6-sample.rs 原样并入（第七轮 W5 修前失败用例）
    #[test]
    fn review6_non_sampled_edit_during_confirmation() {
        use std::io::{Seek, SeekFrom, Write};
        let (d, c) = setup("review6-nonsampled");
        let f = d.join("lib").join("a.mp4");
        let path = f.to_string_lossy();
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        resolve_target(&c, &path, None).unwrap();
        std::fs::rename(&f, d.join("original.mp4")).unwrap();
        std::fs::write(&f, bytes(9, 300_000)).unwrap();
        let t = std::fs::metadata(&f).unwrap().modified().unwrap();
        let before = std::fs::read(&f).unwrap();
        let cf = stale_cf(&c, &path);
        let mut fh = std::fs::OpenOptions::new().write(true).open(&f).unwrap();
        fh.seek(SeekFrom::Start(215000)).unwrap();
        fh.write_all(&[before[215000] ^ 1; 512]).unwrap();
        fh.sync_all().unwrap();
        fh.set_modified(t).unwrap();
        drop(fh);
        assert_ne!(std::fs::read(&f).unwrap(), before);
        let same = identity::capture(&f).as_ref() == Some(&cf.candidate);
        let r = resolve_target(&c, &path, Some(&cf));
        let rows: i64 = c.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0)).unwrap();
        eprintln!("原身份判为相同={same}, 确认被接收={}, 当前行数={rows}", r.is_ok());
        assert!(r.is_err() && rows == 1, "确认期间修改了采样外的内容，不能按之前的确认登记");
    }

    // ================= 第七轮 W5：带确认的调用在每个分支核对同一个候选；高风险时按需完整摘要
    #[test]
    fn w5_confirm_cannot_adopt_file_indexed_by_another_action() {
        // 库级版本的「确认 B 期间另一操作先登记了 C」：B 的确认不能让调用方改用 C
        let (d, c) = setup("w5-refresh");
        let f = d.join("lib").join("a.mp4");
        let path = f.to_string_lossy().to_string();
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        resolve_target(&c, &path, None).unwrap();
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, bytes(2, 300_000)).unwrap();
        let cf_b = stale_cf(&c, &path);
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, bytes(3, 300_000)).unwrap();
        let cf_c = stale_cf(&c, &path);
        let t_c = resolve_target(&c, &path, Some(&cf_c)).unwrap(); // 另一操作登记了 C
        let before = dump(&c);
        let r = resolve_target(&c, &path, Some(&cf_b));
        let fresh = match &r {
            Err(TargetError::Stale { confirm, .. }) => confirm.clone(),
            other => panic!("B 的确认不能用于 C：{other:?}"),
        };
        assert_eq!(dump(&c), before, "拒绝无副作用");
        assert_eq!(fresh.kind, "current");
        // 用户就 C 重新确认 → 才采用 C
        assert_eq!(resolve_target(&c, &path, Some(&fresh)).unwrap().clip_id, t_c.clip_id);
        // 旧行消失后：同一候选的确认仍可登记；换了候选则重新询问
        let (d, c) = setup("w5-vanished");
        let f = d.join("lib").join("a.mp4");
        let path = f.to_string_lossy().to_string();
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        let old = resolve_target(&c, &path, None).unwrap().clip_id;
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, bytes(4, 300_000)).unwrap();
        let cf = stale_cf(&c, &path);
        c.execute("DELETE FROM clips WHERE id=?1", params![old]).unwrap();
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, bytes(5, 300_000)).unwrap();
        assert!(matches!(resolve_target(&c, &path, Some(&cf)), Err(TargetError::Stale { .. })));
        assert_eq!(c.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let cf2 = match resolve_target(&c, &path, Some(&cf)) {
            Err(TargetError::Stale { confirm, .. }) => *confirm,
            other => panic!("{other:?}"),
        };
        let t = resolve_target(&c, &path, Some(&cf2)).unwrap();
        assert!(t.registered);
    }

    #[test]
    fn w5_full_digest_one_pass_cancel_progress_and_gate() {
        use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
        let (d, _c) = setup("w5-digest");
        let f = d.join("big.bin");
        let size: u64 = 64 << 20;
        {
            use std::io::Write;
            let mut w = std::io::BufWriter::new(std::fs::File::create(&f).unwrap());
            let chunk = bytes(7, 1 << 20);
            for _ in 0..64 {
                w.write_all(&chunk).unwrap();
            }
        }
        // 额外读取量 = 一遍文件大小；记录延迟
        let b0 = identity::DIGEST_BYTES.load(Ordering::SeqCst);
        let t0 = std::time::Instant::now();
        let last = AtomicU64::new(0);
        let pg = |done: u64, total: u64| {
            assert_eq!(total, size);
            last.store(done, Ordering::SeqCst);
        };
        let (_id, h) = identity::full_digest(&f, &identity::DigestCtl { cancel: None, progress: Some(&pg) }).unwrap();
        let ms = t0.elapsed().as_millis();
        let read = identity::DIGEST_BYTES.load(Ordering::SeqCst) - b0;
        eprintln!("完整摘要：{} MiB，读取 {} 字节，耗时 {ms} ms（Debug 构建）", size >> 20, read);
        assert!(read >= size && read < size + (1 << 20) * 2, "额外读取量约等于一遍文件（并发测试可能叠加）：{read}");
        assert_eq!(last.load(Ordering::SeqCst), size, "进度到 100%");
        assert_eq!(h.len(), 64);
        // 取消：读到一半置位 → Cancelled，不返回摘要
        let cancel = AtomicBool::new(false);
        let pg2 = |done: u64, _t: u64| {
            if done >= 8 << 20 {
                cancel.store(true, Ordering::SeqCst);
            }
        };
        assert_eq!(
            identity::full_digest(&f, &identity::DigestCtl { cancel: Some(&cancel), progress: Some(&pg2) }),
            Err(identity::DigestError::Cancelled)
        );
        // 并发限制：两个线程同时算（8 MiB 小文件），进度回调里观察到的同时活跃数最大为 1
        let f = d.join("mid.bin");
        std::fs::write(&f, bytes(8, 8 << 20)).unwrap();
        let (_, h) = identity::full_digest(&f, &identity::DigestCtl::NONE).unwrap();
        static ACTIVE: AtomicUsize = AtomicUsize::new(0);
        static MAXA: AtomicUsize = AtomicUsize::new(0);
        let hs: Vec<_> = (0..2)
            .map(|_| {
                let f = f.clone();
                std::thread::spawn(move || {
                    let first = AtomicBool::new(true);
                    let pg = |done: u64, total: u64| {
                        if first.swap(false, Ordering::SeqCst) {
                            let n = ACTIVE.fetch_add(1, Ordering::SeqCst) + 1;
                            MAXA.fetch_max(n, Ordering::SeqCst);
                        }
                        if done == total {
                            ACTIVE.fetch_sub(1, Ordering::SeqCst);
                        }
                    };
                    identity::full_digest(&f, &identity::DigestCtl { cancel: None, progress: Some(&pg) }).unwrap().1
                })
            })
            .collect();
        let hs: Vec<String> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(hs[0], h);
        assert_eq!(hs[1], h);
        assert_eq!(MAXA.load(Ordering::SeqCst), 1, "同一时刻最多一个完整摘要");
    }
}
