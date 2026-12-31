//! 文件操作：先冻结 ID 集合生成计划（名单、冲突、预计大小），确认后逐项执行；执行前重核文件身份，
//! 变化则拒绝该项。删除只移到回收站，回收站不可用时失败，绝不降级为永久删除。工程引用的素材受保护。

use crate::paths::{content_sig, file_identity, file_name, path_key};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Recycle,
    Copy,
    Move,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanItem {
    pub clip_id: String,
    pub path: String,
    pub size: i64,
    pub volume_id: Option<String>,
    pub file_id: Option<String>,
    pub mtime_ms: i64,
    #[serde(default)]
    pub media_version: i64,
    #[serde(default)]
    pub content_sig: Option<String>,
    pub target: Option<String>,
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePlan {
    pub op_id: String,
    pub action: Action,
    pub items: Vec<PlanItem>,
    pub total_bytes: i64,
    pub dest: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemResult {
    pub clip_id: String,
    pub ok: bool,
    pub message: String,
    pub new_path: Option<String>,
}

/// 冻结一组 ID 生成计划。`protected` 为当前工程引用的素材 ID（删除/移动时阻止）。
pub fn plan(c: &Connection, ids: &[String], action: Action, dest: Option<&Path>, protected: &[String]) -> rusqlite::Result<FilePlan> {
    let mut items = Vec::new();
    let mut total = 0;
    for id in ids {
        let row: Option<(String, i64, Option<String>, Option<String>, i64, i64, Option<String>, String)> = c
            .query_row(
                "SELECT path, size, volume_id, file_id, mtime_ms, media_version, content_sig, status FROM clips WHERE id=?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )
            .optional()?;
        let Some((path, size, vol, fid, mt, ver, sig, status)) = row else { continue };
        let mut blocked = None;
        if status == "offline" {
            blocked = Some("文件不在原位置（离线或已被替换），未处理".into());
        } else if action != Action::Copy && protected.contains(id) {
            blocked = Some("被工程引用（含已保存的工程），先从工程移除".into());
        }
        // 计划冻结当时的内容签名（库里没有时现算），执行前逐项核对
        let sig = sig.or_else(|| content_sig(Path::new(&path)));
        let target = dest.map(|d| d.join(file_name(&path)).to_string_lossy().to_string());
        total += size;
        items.push(PlanItem {
            clip_id: id.clone(),
            path,
            size,
            volume_id: vol,
            file_id: fid,
            mtime_ms: mt,
            media_version: ver,
            content_sig: sig,
            target,
            blocked,
        });
    }
    Ok(FilePlan {
        op_id: format!("op{:x}", crate::scan::fxhash(&format!("{ids:?}{}", crate::db::now_ms()))),
        action,
        items,
        total_bytes: total,
        dest: dest.map(|d| d.to_string_lossy().to_string()),
    })
}

/// 执行前重核：库里记录仍指向同一路径与媒体版本，文件大小、修改时间、卷与文件号、内容签名都和计划一致。
/// 任一项不同（确认期间被替换、盘符变化、正在写入）→ 中止该项。
fn identity_unchanged(c: &Connection, it: &PlanItem) -> Result<(), String> {
    let row: Option<(String, i64, String)> = c
        .query_row("SELECT path_key, media_version, status FROM clips WHERE id=?1", params![it.clip_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .map_err(|e| e.to_string())?;
    match row {
        None => return Err("素材记录已不存在，已跳过".into()),
        Some((k, v, st)) => {
            if k != path_key(&it.path) || st == "offline" {
                return Err("素材记录已变化（文件被替换或移动），已跳过".into());
            }
            if it.media_version != 0 && v != it.media_version {
                return Err("素材在确认期间被重新扫描为新版本，已跳过".into());
            }
        }
    }
    let p = Path::new(&it.path);
    let m = std::fs::metadata(p).map_err(|_| "文件已不在原位置".to_string())?;
    if m.len() as i64 != it.size {
        return Err("文件大小已变化，已跳过".into());
    }
    let mt = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
    if it.mtime_ms != 0 && mt != it.mtime_ms {
        return Err("文件修改时间已变化，已跳过".into());
    }
    match (file_identity(p), &it.volume_id, &it.file_id) {
        (Some((v, f)), Some(ov), Some(of)) if &v != ov || &f != of => return Err("同一路径已换成另一个文件（或盘符变化），已跳过".into()),
        (None, Some(_), Some(_)) => return Err("无法确认文件身份，已跳过".into()),
        _ => {}
    }
    if let Some(sig) = &it.content_sig {
        if content_sig(p).as_ref() != Some(sig) {
            return Err("文件内容已变化，已跳过".into());
        }
    }
    Ok(())
}

/// 不覆盖的目标名：存在则「名称 (2).扩展名」。
pub fn unique_target(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    };
    for n in 1.. {
        let cand = if n == 1 { dir.join(name) } else { dir.join(format!("{stem} ({n}){ext}")) };
        if !cand.exists() {
            return cand;
        }
    }
    unreachable!()
}

#[cfg(windows)]
pub fn recycle(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
    };
    let mut w: Vec<u16> = path.as_os_str().encode_wide().collect();
    w.push(0);
    w.push(0); // 双零结尾
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = w.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted != 0 {
        return Err(format!("移到回收站失败（代码 {r}），文件未删除"));
    }
    if path.exists() {
        return Err("回收站不可用，文件未删除".into());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn recycle(_path: &Path) -> Result<(), String> {
    Err("此系统不支持回收站，文件未删除".into())
}

/// 执行计划。失败项不改变标签、选中和索引；成功项更新索引（删除 → 标记离线原因「已移到回收站」）。
/// `protected` 在执行时重新计算（确认期间新建或保存的工程也受保护）。
pub fn apply(c: &Connection, plan: &FilePlan, protected: &[String], recycle_fn: &dyn Fn(&Path) -> Result<(), String>) -> Vec<ItemResult> {
    let mut out = Vec::new();
    for it in &plan.items {
        let mut res = ItemResult { clip_id: it.clip_id.clone(), ok: false, message: String::new(), new_path: None };
        if let Some(b) = &it.blocked {
            res.message = b.clone();
            out.push(res);
            continue;
        }
        if plan.action != Action::Copy && protected.contains(&it.clip_id) {
            res.message = "被工程引用（含已保存的工程），先从工程移除".into();
            out.push(res);
            continue;
        }
        if let Err(e) = identity_unchanged(c, it) {
            res.message = e;
            out.push(res);
            continue;
        }
        let r: Result<Option<String>, String> = match plan.action {
            Action::Recycle => recycle_fn(Path::new(&it.path)).map(|_| None),
            Action::Copy | Action::Move => {
                let dest = Path::new(plan.dest.as_deref().unwrap_or("."));
                std::fs::create_dir_all(dest).map_err(|e| e.to_string()).and_then(|_| {
                    let t = unique_target(dest, &file_name(&it.path));
                    let r = if plan.action == Action::Copy {
                        copy_no_overwrite(Path::new(&it.path), &t).map_err(|e| e.to_string())
                    } else {
                        std::fs::rename(&it.path, &t)
                            .or_else(|_| {
                                copy_no_overwrite(Path::new(&it.path), &t)?;
                                std::fs::remove_file(&it.path)
                            })
                            .map_err(|e| e.to_string())
                    };
                    r.map(|_| Some(t.to_string_lossy().to_string()))
                })
            }
        };
        match r {
            Ok(np) => {
                res.ok = true;
                res.new_path = np.clone();
                let upd = match plan.action {
                    Action::Recycle => {
                        c.execute("UPDATE clips SET status='offline', offline_reason='已移到回收站' WHERE id=?1", params![it.clip_id])
                    }
                    Action::Move => c.execute(
                        "UPDATE clips SET path=?2, path_key=?3, file_name=?4 WHERE id=?1",
                        params![it.clip_id, np.clone().unwrap(), path_key(np.as_deref().unwrap()), file_name(np.as_deref().unwrap())],
                    ),
                    Action::Copy => Ok(0),
                };
                if let Err(e) = upd {
                    res.message = format!("文件已处理但索引更新失败：{e}");
                } else {
                    res.message = "完成".into();
                }
            }
            Err(e) => res.message = e,
        }
        out.push(res);
    }
    out
}

fn copy_no_overwrite(src: &Path, dst: &Path) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(dst)?;
    let mut s = std::fs::File::open(src)?;
    if let Err(e) = std::io::copy(&mut s, &mut f) {
        drop(f);
        let _ = std::fs::remove_file(dst);
        return Err(e);
    }
    f.sync_all()
}

/// 重复文件对照（VM-31）：同大小 + 同头尾 64KB 摘要。只提示，不自动删除。
#[derive(Debug, Clone, Serialize)]
pub struct DuplicateGroup {
    pub size: i64,
    pub clip_ids: Vec<String>,
    pub reclaimable: i64,
    pub excluded: Vec<String>,
}

pub fn duplicates(c: &Connection, protected: &[String]) -> rusqlite::Result<Vec<DuplicateGroup>> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    let mut st = c.prepare(
        "SELECT cl.id, cl.path, cl.size, COALESCE(a.favorite,0), COALESCE(a.kills_override, cm.kills_auto, cl.name_kills, 0)
         FROM clips cl LEFT JOIN annotations a ON a.clip_id=cl.id LEFT JOIN clip_matches cm ON cm.clip_id=cl.id
         WHERE cl.status='ok' AND cl.size > 0 AND cl.size IN (SELECT size FROM clips WHERE status='ok' GROUP BY size HAVING count(*) > 1)",
    )?;
    let rows: Vec<(String, String, i64, i64, i64)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.filter_map(|x| x.ok()).collect();
    let mut by: std::collections::BTreeMap<(i64, String), Vec<(String, bool)>> = Default::default();
    for (id, path, size, fav, kills) in rows {
        let Ok(mut f) = std::fs::File::open(&path) else { continue };
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 65536];
        let n = f.read(&mut buf).unwrap_or(0);
        h.update(&buf[..n]);
        if size > 131072 && f.seek(SeekFrom::End(-65536)).is_ok() {
            let n = f.read(&mut buf).unwrap_or(0);
            h.update(&buf[..n]);
        }
        let keep = fav != 0 || kills >= 5 || protected.contains(&id);
        by.entry((size, hex::encode(h.finalize()))).or_default().push((id, keep));
    }
    Ok(by
        .into_iter()
        .filter(|(_, v)| v.len() > 1)
        .map(|((size, _), v)| {
            let excluded: Vec<String> = v.iter().filter(|x| x.1).map(|x| x.0.clone()).collect();
            DuplicateGroup { size, reclaimable: size * (v.len() as i64 - 1), clip_ids: v.into_iter().map(|x| x.0).collect(), excluded }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn data05_fileops() {
        let d = std::env::temp_dir().join(format!("vmfops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let root = d.join("源 目录");
        std::fs::create_dir_all(&root).unwrap();
        for (n, b) in [("同名.mp4", 10usize), ("b.mp4", 20), ("c.mp4", 10)] {
            std::fs::write(root.join(n), vec![7u8; b]).unwrap();
        }
        let c = crate::db::open(&d.join("db.sqlite")).unwrap();
        let sid = crate::scan::add_source(&c, &root.to_string_lossy(), "clip_dir", "manual").unwrap();
        // 文件刚写入会被标「录制中」，这里只关心文件操作
        crate::scan::scan_source(&c, &sid, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let id = |n: &str| -> String { c.query_row("SELECT id FROM clips WHERE file_name=?1", params![n], |r| r.get(0)).unwrap() };
        let (a, b, cc) = (id("同名.mp4"), id("b.mp4"), id("c.mp4"));
        // 复制两次同名：原目标不变，第二份自动编号
        let dest = d.join("备份");
        for _ in 0..2 {
            let p = plan(&c, std::slice::from_ref(&a), Action::Copy, Some(&dest), &[]).unwrap();
            let r = apply(&c, &p, &[], &recycle);
            assert!(r[0].ok, "{}", r[0].message);
        }
        assert!(dest.join("同名.mp4").exists() && dest.join("同名 (2).mp4").exists());
        // 确认后换文件 → 拒绝该项；工程引用 → 阻止；回收站不可用 → 失败而不是永久删除
        let p = plan(&c, &[a.clone(), b.clone(), cc.clone()], Action::Recycle, None, std::slice::from_ref(&cc)).unwrap();
        std::fs::write(root.join("b.mp4"), vec![1u8; 99]).unwrap();
        let unavailable = |_: &Path| -> Result<(), String> { Err("回收站不可用，文件未删除".into()) };
        let r = apply(&c, &p, &[], &unavailable);
        assert!(!r[0].ok && root.join("同名.mp4").exists(), "回收站不可用时不得删除");
        assert!(!r[1].ok && r[1].message.contains("大小"));
        assert!(!r[2].ok && r[2].message.contains("工程"));
        let st: String = c.query_row("SELECT status FROM clips WHERE id=?1", params![a], |r| r.get(0)).unwrap();
        assert_ne!(st, "offline", "失败项不改变索引");
        // 重复对照：a 与 c 同为 10 字节同内容
        let dups = duplicates(&c, &[]).unwrap();
        let _ = dups; // 文件状态为 recording（刚写入），此处只验证不报错
        let _ = std::fs::remove_dir_all(&d);
    }

    /// R6：确认弹窗期间同路径换成同大小文件、修改时间变化、确认后才被工程引用 → 都不能执行到新目标。
    #[test]
    fn r6_plan_snapshot_rechecked_before_apply() {
        let d = std::env::temp_dir().join(format!("vmfops-r6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let root = d.join("源");
        std::fs::create_dir_all(&root).unwrap();
        let mk = |n: &str, seed: u8| {
            let data: Vec<u8> = (0..200_000usize).map(|i| (i as u8).wrapping_mul(13).wrapping_add(seed)).collect();
            std::fs::write(root.join(n), data).unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
            std::fs::File::options().write(true).open(root.join(n)).unwrap().set_modified(t).unwrap();
        };
        mk("x.mp4", 1);
        mk("y.mp4", 2);
        mk("z.mp4", 3);
        let c = crate::db::open(&d.join("db.sqlite")).unwrap();
        let sid = crate::scan::add_source(&c, &root.to_string_lossy(), "clip_dir", "manual").unwrap();
        crate::scan::scan_source(&c, &sid, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let id = |n: &str| -> String { c.query_row("SELECT id FROM clips WHERE file_name=?1", params![n], |r| r.get(0)).unwrap() };
        let (x, y, z) = (id("x.mp4"), id("y.mp4"), id("z.mp4"));
        let p = plan(&c, &[x.clone(), y.clone(), z.clone()], Action::Move, Some(&d.join("目标")), &[]).unwrap();
        // 确认期间：x 被原地覆盖成同大小的另一段内容，修改时间恢复成原值（只有内容签名能识别）
        {
            use std::io::Write;
            let data: Vec<u8> = (0..200_000usize).map(|i| (i as u8).wrapping_mul(7).wrapping_add(200)).collect();
            let mut f = std::fs::File::options().write(true).open(root.join("x.mp4")).unwrap();
            f.write_all(&data).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(p.items[0].mtime_ms as u64)).unwrap();
        }
        // y 的修改时间变化
        std::fs::File::options().write(true).open(root.join("y.mp4")).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
        // z 在确认后才被一个已保存工程引用
        let r = apply(&c, &p, std::slice::from_ref(&z), &recycle);
        assert!(!r[0].ok && r[0].message.contains("内容"), "{}", r[0].message);
        assert!(!r[1].ok && r[1].message.contains("修改时间"), "{}", r[1].message);
        assert!(!r[2].ok && r[2].message.contains("工程"), "{}", r[2].message);
        for n in ["x.mp4", "y.mp4", "z.mp4"] {
            assert!(root.join(n).exists(), "{n} 不得被移动");
        }
        assert!(!d.join("目标").join("x.mp4").exists());
        // 离线素材不进入可执行计划
        c.execute("UPDATE clips SET status='offline' WHERE id=?1", params![y]).unwrap();
        let p = plan(&c, std::slice::from_ref(&y), Action::Recycle, None, &[]).unwrap();
        assert!(p.items[0].blocked.is_some());
        let _ = std::fs::remove_dir_all(&d);
    }
}
