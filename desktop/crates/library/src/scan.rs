//! 差异扫描：只有完整枚举成功才把未见条目标离线；改名保持 ID；同路径换文件增加媒体版本；
//! 写入未稳定先标「录制中」；本应用的导出、代理和临时文件不入库。

use crate::db::now_ms;
use crate::matchsync;
use crate::paths::{content_sig, file_identity, file_name, path_key};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const VIDEO_EXT: &[&str] = &["mp4", "mov", "mkv", "webm", "m4v", "flv", "avi"];
const SKIP_DIRS: &[&str] = &["videoexporttmp", "snapshot", "cover", "temp", "tmp", "cache", "thumb", "thumbs", "poster", ".vm-cache"];
/// 修改时间距今少于该值视为可能仍在写入。
pub const STABLE_MS: i64 = 8_000;

#[derive(Debug, Clone, Default, Serialize)]
pub struct ScanStats {
    pub source_id: String,
    pub files: usize,
    pub added: usize,
    pub renamed: usize,
    pub replaced: usize,
    /// 同一文件内容变化（续录、写入完成），保留 ID
    pub updated: usize,
    pub recording: usize,
    pub offline: usize,
    pub restored: usize,
    pub skipped_outputs: usize,
    pub complete: bool,
    pub error: Option<String>,
}

pub fn add_source(c: &Connection, root: &str, kind: &str, origin: &str) -> rusqlite::Result<String> {
    let key = path_key(root);
    if let Some(id) = c.query_row("SELECT id FROM sources WHERE root_key=?1", params![key], |r| r.get::<_, String>(0)).optional()? {
        return Ok(id);
    }
    let id = format!("s{:x}", fxhash(&key));
    c.execute("INSERT INTO sources(id, kind, root, root_key, origin) VALUES(?1,?2,?3,?4,?5)", params![id, kind, root, key, origin])?;
    Ok(id)
}

pub fn fxhash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn is_video(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map_or(false, |e| VIDEO_EXT.contains(&e.to_lowercase().as_str()))
}

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// 文件名推断击杀数（仅辅助）：词边界区分，避免分辨率 4K、单词 space 误判。
pub fn kills_from_name(name: &str) -> i64 {
    let low = name.to_lowercase();
    if low.contains("五杀") || low.contains("团灭") {
        return 5;
    }
    if low.contains("四杀") {
        return 4;
    }
    if low.contains("三杀") {
        return 3;
    }
    let toks: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let has = |w: &str| toks.iter().any(|t| *t == w);
    let resolution = toks.iter().any(|t| ["2160p", "uhd", "3840", "2160", "4kuhd", "hdr"].contains(t));
    if has("ace") || has("penta") || has("5k") {
        return 5;
    }
    if (has("4k") && !resolution) || has("quadra") {
        return 4;
    }
    if has("3k") || has("triple") {
        return 3;
    }
    0
}

pub fn register_output(c: &Connection, path: &str, kind: &str, job_id: Option<&str>) -> rusqlite::Result<()> {
    c.execute(
        "INSERT OR REPLACE INTO outputs(path_key, path, kind, job_id, created_ms) VALUES(?1,?2,?3,?4,?5)",
        params![path_key(path), path, kind, job_id, now_ms()],
    )?;
    Ok(())
}

fn walk(root: &Path, cancel: &AtomicBool, out: &mut Vec<(PathBuf, std::fs::Metadata)>) -> Result<(), String> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        let rd = std::fs::read_dir(&d).map_err(|e| format!("无法读取目录：{e}"))?;
        for e in rd {
            let e = e.map_err(|e| format!("枚举失败：{e}"))?;
            let p = e.path();
            let ft = e.file_type().map_err(|e| e.to_string())?;
            if ft.is_dir() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if !SKIP_DIRS.contains(&n.as_str()) {
                    stack.push(p);
                }
            } else if ft.is_file() && is_video(&p) {
                if let Ok(m) = e.metadata() {
                    out.push((p, m));
                }
            }
        }
    }
    Ok(())
}

/// 把原记录移出该路径：保留收藏、对局、工程引用在旧 ID 上，标离线并说明原因。新文件另起新 ID。
pub fn supersede(c: &Connection, id: &str, key: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE clips SET path_key=?2, status='offline', offline_reason='原位置已换成另一个文件（原收藏与对局信息仍在这条记录上）' WHERE id=?1",
        params![id, format!("{key}#superseded:{id}")],
    )?;
    c.execute("DELETE FROM cache_entries WHERE clip_id=?1", params![id])?;
    Ok(())
}

pub fn scan_source(c: &Connection, source_id: &str, cancel: &AtomicBool) -> rusqlite::Result<ScanStats> {
    let (root, gen): (String, i64) =
        c.query_row("SELECT root, scan_gen + 1 FROM sources WHERE id=?1", params![source_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut st = ScanStats { source_id: source_id.into(), ..Default::default() };
    let rootp = Path::new(&root);
    if !rootp.is_dir() {
        c.execute("UPDATE sources SET online=0, last_error='目录不可用（可能是外接盘未连接）' WHERE id=?1", params![source_id])?;
        st.error = Some("目录不可用".into());
        return Ok(st); // 不动已有索引
    }
    let mut files = Vec::new();
    let walked = walk(rootp, cancel, &mut files);
    let now = now_ms();
    for (p, m) in &files {
        let path = p.to_string_lossy().to_string();
        let key = path_key(&path);
        let name = file_name(&path);
        if crate::is_internal_name(&name)
            || c.query_row("SELECT 1 FROM outputs WHERE path_key=?1", params![key], |_| Ok(())).optional()?.is_some()
        {
            st.skipped_outputs += 1;
            continue;
        }
        st.files += 1;
        let size = m.len() as i64;
        let mt = mtime_ms(m);
        let recording = now - mt < STABLE_MS;
        let existing: Option<(String, i64, i64, String, Option<String>, Option<String>, Option<String>)> = c
            .query_row(
                "SELECT id, size, mtime_ms, status, volume_id, file_id, content_sig FROM clips WHERE path_key=?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()?;
        let ident = file_identity(p);
        match existing {
            Some((id, osize, omt, status, ovol, ofid, osig)) => {
                let identity_differs = matches!((&ident, &ovol, &ofid), (Some((v, f)), Some(ov), Some(of)) if v != ov || f != of);
                let changed = osize != size || omt != mt || identity_differs;
                let sig = if changed || osig.is_none() { content_sig(p) } else { osig.clone() };
                // 同路径换文件 ≠ 原地续录：文件身份变了，或已完成的录像（≥128 KiB）中段内容不同 → 视为另一个文件
                let replaced = identity_differs
                    || (changed && status != "recording" && osize >= 131_072 && matches!((&osig, &sig), (Some(a), Some(b)) if a != b));
                if replaced {
                    st.replaced += 1;
                    // 让位、登记新行、回填关联整体成功或整体撤销（与重连共用同一做法）
                    crate::db::with_savepoint(c, "vm_scan_replace", || -> rusqlite::Result<()> {
                        supersede(c, &id, &key)?;
                        let nid = matchsync::register_file(c, &path, Some(source_id), size, mt)?;
                        c.execute(
                            "UPDATE clips SET volume_id=?2, file_id=?3, seen_gen=?4, status=?5, name_kills=?6, content_sig=?7 WHERE id=?1",
                            params![
                                nid,
                                ident.as_ref().map(|x| &x.0),
                                ident.as_ref().map(|x| &x.1),
                                gen,
                                if recording { "recording" } else { "ok" },
                                kills_from_name(&name),
                                sig
                            ],
                        )?;
                        c.execute("UPDATE clips SET superseded_by=?2 WHERE id=?1", params![id, nid])?;
                        Ok(())
                    })?;
                } else if changed {
                    // 同一文件内容变化（续录、写入完成）：保留 ID 与人工标记，媒体版本 +1，探测与缓存作废
                    st.updated += 1;
                    c.execute(
                        "UPDATE clips SET size=?2, mtime_ms=?3, media_version=media_version+1, probe_json=NULL, duration_ms=NULL, status=?4,
                         volume_id=?5, file_id=?6, seen_gen=?7, offline_reason=NULL, content_sig=?8, source_id=?9 WHERE id=?1",
                        params![
                            id,
                            size,
                            mt,
                            if recording { "recording" } else { "ok" },
                            ident.as_ref().map(|x| &x.0),
                            ident.as_ref().map(|x| &x.1),
                            gen,
                            sig,
                            source_id
                        ],
                    )?;
                    c.execute("DELETE FROM cache_entries WHERE clip_id=?1", params![id])?;
                } else {
                    if status == "offline" {
                        st.restored += 1;
                    }
                    let new_status = if status == "offline" || status == "recording" {
                        if recording {
                            "recording"
                        } else {
                            "ok"
                        }
                    } else {
                        status.as_str()
                    };
                    c.execute(
                        "UPDATE clips SET seen_gen=?2, status=?3, offline_reason=NULL, source_id=?4, content_sig=COALESCE(content_sig, ?5) WHERE id=?1",
                        params![id, gen, new_status, source_id, sig],
                    )?;
                }
                if recording {
                    st.recording += 1;
                }
            }
            None => {
                // 改名/移动：同卷同文件号且大小一致的旧条目（原路径已不存在）
                let moved: Option<(String, String)> = match &ident {
                    Some((v, f)) => c
                        .query_row("SELECT id, path FROM clips WHERE volume_id=?1 AND file_id=?2 AND size=?3", params![v, f, size], |r| {
                            Ok((r.get(0)?, r.get(1)?))
                        })
                        .optional()?,
                    None => None,
                };
                // 原路径已不存在，或原路径上已是另一个文件（身份不同）才算移动
                let moved = moved.filter(|(_, old)| !Path::new(old).exists() || file_identity(Path::new(old)).as_ref() != ident.as_ref());
                if let Some((id, _old)) = moved {
                    st.renamed += 1;
                    c.execute(
                        "UPDATE clips SET path=?2, path_key=?3, file_name=?4, seen_gen=?5, status='ok', offline_reason=NULL, source_id=?6 WHERE id=?1",
                        params![id, path, key, name, gen, source_id],
                    )?;
                } else {
                    st.added += 1;
                    let id = matchsync::register_file(c, &path, Some(source_id), size, mt)?;
                    c.execute(
                        "UPDATE clips SET volume_id=?2, file_id=?3, seen_gen=?4, status=?5, name_kills=?6, content_sig=?7 WHERE id=?1",
                        params![
                            id,
                            ident.as_ref().map(|x| &x.0),
                            ident.as_ref().map(|x| &x.1),
                            gen,
                            if recording { "recording" } else { "ok" },
                            kills_from_name(&name),
                            content_sig(p)
                        ],
                    )?;
                    if recording {
                        st.recording += 1;
                    }
                }
            }
        }
    }
    match walked {
        Ok(()) if !cancel.load(Ordering::Relaxed) => {
            st.offline = c.execute(
                "UPDATE clips SET status='offline', offline_reason='文件不在原位置' WHERE source_id=?1 AND seen_gen < ?2 AND status != 'offline'",
                params![source_id, gen],
            )?;
            c.execute(
                "UPDATE sources SET online=1, scan_gen=?2, last_ok_ms=?3, last_error=NULL WHERE id=?1",
                params![source_id, gen, now],
            )?;
            st.complete = true;
        }
        Ok(()) => st.error = Some("已取消".into()),
        Err(e) => {
            c.execute("UPDATE sources SET last_error=?2 WHERE id=?1", params![source_id, e])?;
            st.error = Some(e);
        }
    }
    Ok(st)
}

/// 「录制中」条目复核：连续两次大小和修改时间一致且已过稳定期 → ok（等待探测）。
pub fn recheck_recording(c: &Connection) -> rusqlite::Result<usize> {
    let mut st = c.prepare("SELECT id, path, size, mtime_ms FROM clips WHERE status='recording'")?;
    let rows: Vec<(String, String, i64, i64)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.filter_map(|x| x.ok()).collect();
    drop(st);
    let now = now_ms();
    let mut n = 0;
    for (id, path, size, mt) in rows {
        let Ok(m) = std::fs::metadata(&path) else { continue };
        let (ns, nm) = (m.len() as i64, mtime_ms(&m));
        if ns == size && nm == mt && now - nm >= STABLE_MS {
            c.execute("UPDATE clips SET status='ok' WHERE id=?1", params![id])?;
            n += 1;
        } else {
            c.execute("UPDATE clips SET size=?2, mtime_ms=?3 WHERE id=?1", params![id, ns, nm])?;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn name_kills_boundaries() {
        assert_eq!(kills_from_name("三杀时刻_芮娜.mp4"), 3);
        assert_eq!(kills_from_name("my_ACE_clip.mp4"), 5);
        assert_eq!(kills_from_name("space_walk.mp4"), 0);
        assert_eq!(kills_from_name("replay_4K_2160p.mp4"), 0);
        assert_eq!(kills_from_name("round_4k.mp4"), 4);
    }

    fn touch(p: &Path, bytes: usize, age_ms: i64) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![1u8; bytes]).unwrap();
        let t = std::time::SystemTime::now() - std::time::Duration::from_millis(age_ms as u64);
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(t).unwrap();
    }

    #[test]
    fn diff_scan_offline_rename_replace() {
        let d = std::env::temp_dir().join(format!("vmscan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let root = d.join("录像 目录");
        touch(&root.join("m1/三杀 A.mp4"), 100, 60_000);
        touch(&root.join("m1/b.mp4"), 200, 60_000);
        touch(&root.join("m2/正在录.mp4"), 50, 0);
        touch(&root.join(".vm-export-x.partial.mp4"), 10, 60_000);
        touch(&root.join("cache/c.mp4"), 10, 60_000);
        touch(&root.join("成片.mp4"), 10, 60_000);
        let c = crate::db::open(&d.join("db.sqlite")).unwrap();
        register_output(&c, &root.join("成片.mp4").to_string_lossy(), "export", Some("j1")).unwrap();
        let sid = add_source(&c, &root.to_string_lossy(), "clip_dir", "manual").unwrap();
        let no = AtomicBool::new(false);
        let s = scan_source(&c, &sid, &no).unwrap();
        assert!(s.complete);
        assert_eq!((s.files, s.added, s.recording, s.skipped_outputs), (3, 3, 1, 2));
        let a_id: String = c.query_row("SELECT id FROM clips WHERE file_name='三杀 A.mp4'", [], |r| r.get(0)).unwrap();
        crate::annotate::set(&c, &a_id, &crate::annotate::AnnotationChange { favorite: Some(true), ..Default::default() }).unwrap();
        // 改名：ID 和收藏保留
        std::fs::rename(root.join("m1/三杀 A.mp4"), root.join("m1/改名后.mp4")).unwrap();
        // 同路径替换（小文件不足 128 KiB，按身份判定：先删后写 → 新文件号）
        let b_old: String = c.query_row("SELECT id FROM clips WHERE file_name='b.mp4'", [], |r| r.get(0)).unwrap();
        crate::annotate::set(&c, &b_old, &crate::annotate::AnnotationChange { favorite: Some(true), ..Default::default() }).unwrap();
        std::fs::remove_file(root.join("m1/b.mp4")).unwrap();
        touch(&root.join("m1/占位.mp4"), 1, 60_000); // 占住旧文件号，避免系统立刻复用
        touch(&root.join("m1/b.mp4"), 300, 30_000);
        let s = scan_source(&c, &sid, &no).unwrap();
        assert_eq!((s.renamed, s.replaced), (1, 1), "{s:?}");
        let a2: String = c.query_row("SELECT id FROM clips WHERE file_name='改名后.mp4'", [], |r| r.get(0)).unwrap();
        assert_eq!(a2, a_id);
        assert!(crate::annotate::get(&c, &a_id).unwrap().favorite);
        // R6：换进来的文件是新 ID，不继承旧收藏；旧记录保留收藏并标离线、指向新记录
        let b_new: String = c
            .query_row("SELECT id FROM clips WHERE path_key=?1", params![path_key(&root.join("m1/b.mp4").to_string_lossy())], |r| r.get(0))
            .unwrap();
        assert_ne!(b_new, b_old);
        assert!(!crate::annotate::get(&c, &b_new).unwrap().favorite, "新文件不得继承收藏");
        assert!(crate::annotate::get(&c, &b_old).unwrap().favorite, "旧记录的收藏保留");
        let (st_old, sup): (String, Option<String>) =
            c.query_row("SELECT status, superseded_by FROM clips WHERE id=?1", params![b_old], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((st_old.as_str(), sup.as_deref()), ("offline", Some(b_new.as_str())));
        std::fs::remove_file(root.join("m1/占位.mp4")).unwrap();
        // 外接盘断开：目录不存在 → 不清空索引
        std::fs::rename(&root, d.join("拔掉")).unwrap();
        let s = scan_source(&c, &sid, &no).unwrap();
        assert!(!s.complete);
        let n: i64 = c.query_row("SELECT count(*) FROM clips WHERE status='offline' AND superseded_by IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        // 重连
        std::fs::rename(d.join("拔掉"), &root).unwrap();
        std::fs::remove_file(root.join("m1/b.mp4")).unwrap();
        let s = scan_source(&c, &sid, &no).unwrap();
        assert!(s.complete);
        assert_eq!(s.offline, 2, "b.mp4 与占位文件");
        // 取消：不标离线
        let yes = AtomicBool::new(true);
        std::fs::remove_file(root.join("m1/改名后.mp4")).unwrap();
        let s = scan_source(&c, &sid, &yes).unwrap();
        assert!(!s.complete);
        let st: String = c.query_row("SELECT status FROM clips WHERE id=?1", params![a_id], |r| r.get(0)).unwrap();
        assert_eq!(st, "ok");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn write_big(p: &Path, seed: u8, len: usize, age_ms: i64) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let data: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
        std::fs::write(p, data).unwrap();
        let t = std::time::SystemTime::now() - std::time::Duration::from_millis(age_ms as u64);
        std::fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
    }

    /// R6：同路径原地覆盖（文件号不变）与原地续录（追加）必须分开处理。
    #[test]
    fn r6_overwrite_in_place_vs_continued_recording() {
        let d = std::env::temp_dir().join(format!("vmscan-r6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let root = d.join("录像");
        write_big(&root.join("a.mp4"), 1, 300_000, 60_000);
        write_big(&root.join("rec.mp4"), 2, 200_000, 60_000);
        let c = crate::db::open(&d.join("db.sqlite")).unwrap();
        let sid = add_source(&c, &root.to_string_lossy(), "clip_dir", "manual").unwrap();
        let no = AtomicBool::new(false);
        scan_source(&c, &sid, &no).unwrap();
        let id = |n: &str| -> String {
            c.query_row("SELECT id FROM clips WHERE path_key=?1", params![path_key(&root.join(n).to_string_lossy())], |r| r.get(0)).unwrap()
        };
        let (a, rec) = (id("a.mp4"), id("rec.mp4"));
        for x in [&a, &rec] {
            crate::annotate::set(
                &c,
                x,
                &crate::annotate::AnnotationChange { favorite: Some(true), kills_override: Some(Some(0)), ..Default::default() },
            )
            .unwrap();
        }
        // 原地覆盖：同一文件句柄截断重写成另一段内容（文件号不变）
        {
            use std::io::Write;
            let data: Vec<u8> = (0..310_000usize).map(|i| (i as u8).wrapping_mul(17).wrapping_add(99)).collect();
            let mut f = std::fs::File::options().write(true).truncate(true).open(root.join("a.mp4")).unwrap();
            f.write_all(&data).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_millis(30_000)).unwrap();
        }
        // 原地续录：只在末尾追加
        {
            use std::io::Write;
            let mut f = std::fs::File::options().append(true).open(root.join("rec.mp4")).unwrap();
            f.write_all(&vec![5u8; 100_000]).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_millis(30_000)).unwrap();
        }
        let s = scan_source(&c, &sid, &no).unwrap();
        assert_eq!((s.replaced, s.updated), (1, 1), "{s:?}");
        assert_ne!(id("a.mp4"), a, "覆盖后的新内容另起 ID");
        assert!(!crate::annotate::get(&c, &id("a.mp4")).unwrap().favorite);
        assert_eq!(crate::annotate::get(&c, &a).unwrap().kills_override, Some(0), "旧记录手工值保留");
        assert_eq!(id("rec.mp4"), rec, "续录保留 ID");
        let (ver, fav): (i64, bool) = (
            c.query_row("SELECT media_version FROM clips WHERE id=?1", params![rec], |r| r.get(0)).unwrap(),
            crate::annotate::get(&c, &rec).unwrap().favorite,
        );
        assert_eq!((ver, fav), (2, true));
        // 再扫一次稳定：不产生新记录
        let s = scan_source(&c, &sid, &no).unwrap();
        assert_eq!((s.added, s.replaced, s.updated), (0, 0, 0), "{s:?}");
        let n: i64 = c.query_row("SELECT count(*) FROM clips", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
        let _ = std::fs::remove_dir_all(&d);
    }
}
