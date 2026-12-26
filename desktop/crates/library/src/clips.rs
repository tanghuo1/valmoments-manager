//! 素材记录读写：探测结果、媒体版本、缓存登记与淘汰、回放目录。

use crate::db::now_ms;
use crate::paths::path_key;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ClipFile {
    pub id: String,
    pub path: String,
    pub size: i64,
    pub media_version: i64,
    pub status: String,
    pub probe_json: Option<String>,
}

pub fn get(c: &Connection, id: &str) -> rusqlite::Result<Option<ClipFile>> {
    c.query_row("SELECT id, path, size, media_version, status, probe_json FROM clips WHERE id=?1", params![id], |r| {
        Ok(ClipFile { id: r.get(0)?, path: r.get(1)?, size: r.get(2)?, media_version: r.get(3)?, status: r.get(4)?, probe_json: r.get(5)? })
    })
    .optional()
}

/// 需要探测的素材（可见区优先由调用方传 ids；None 取全部未探测）。
pub fn needing_probe(c: &Connection, limit: usize) -> rusqlite::Result<Vec<(String, String, i64)>> {
    let mut st =
        c.prepare("SELECT id, path, media_version FROM clips WHERE status='ok' AND probe_json IS NULL ORDER BY time_ms DESC LIMIT ?1")?;
    let v = st.query_map(params![limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.filter_map(|x| x.ok()).collect();
    Ok(v)
}

/// 写入探测结果；若媒体版本已变（文件被替换），丢弃这次结果。
#[allow(clippy::too_many_arguments)]
pub fn store_probe(
    c: &Connection,
    id: &str,
    media_version: i64,
    probe_json: &str,
    duration_ms: i64,
    w: i64,
    h: i64,
    fps: (i64, i64),
    codec: &str,
) -> rusqlite::Result<bool> {
    let n = c.execute(
        "UPDATE clips SET probe_json=?3, duration_ms=?4, width=?5, height=?6, fps_num=?7, fps_den=?8, codec=?9, probe_version=1 WHERE id=?1 AND media_version=?2",
        params![id, media_version, probe_json, duration_ms, w, h, fps.0, fps.1, codec],
    )?;
    Ok(n == 1)
}

pub fn mark_probe_failed(c: &Connection, id: &str, media_version: i64, status: &str, reason: &str) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE clips SET status=?3, offline_reason=?4 WHERE id=?1 AND media_version=?2",
        params![id, media_version, status, reason],
    )?;
    Ok(())
}

pub fn touch_cache(c: &Connection, key: &str, kind: &str, path: &str, bytes: i64, clip_id: Option<&str>) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO cache_entries(key, kind, path, bytes, clip_id, last_used_ms) VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(key) DO UPDATE SET last_used_ms=excluded.last_used_ms, bytes=excluded.bytes, path=excluded.path",
        params![key, kind, path, bytes, clip_id, now_ms()],
    )?;
    Ok(())
}

pub fn cache_hit(c: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    let p: Option<String> = c.query_row("SELECT path FROM cache_entries WHERE key=?1", params![key], |r| r.get(0)).optional()?;
    if let Some(p) = &p {
        if !std::path::Path::new(p).is_file() {
            c.execute("DELETE FROM cache_entries WHERE key=?1", params![key])?;
            return Ok(None);
        }
        c.execute("UPDATE cache_entries SET last_used_ms=?2 WHERE key=?1", params![key, now_ms()])?;
    }
    Ok(p)
}

/// 按最近使用淘汰，直到该类缓存不超过 `max_bytes`。只删本应用登记的缓存文件；`in_use` 中的键加锁不删。
pub fn evict(c: &Connection, kind: &str, max_bytes: i64, in_use: &[String]) -> rusqlite::Result<(usize, i64)> {
    let total: i64 = c.query_row("SELECT COALESCE(sum(bytes),0) FROM cache_entries WHERE kind=?1", params![kind], |r| r.get(0))?;
    if total <= max_bytes {
        return Ok((0, total));
    }
    let mut st = c.prepare("SELECT key, path, bytes FROM cache_entries WHERE kind=?1 ORDER BY last_used_ms ASC")?;
    let rows: Vec<(String, String, i64)> =
        st.query_map(params![kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.filter_map(|x| x.ok()).collect();
    drop(st);
    let (mut cur, mut n) = (total, 0);
    for (k, p, b) in rows {
        if cur <= max_bytes {
            break;
        }
        if in_use.contains(&k) {
            continue;
        }
        let _ = std::fs::remove_file(&p);
        c.execute("DELETE FROM cache_entries WHERE key=?1", params![k])?;
        cur -= b;
        n += 1;
    }
    Ok((n, cur))
}

/// 对局回放（.vrf）：只登记，不解析；match_key 取文件名（小写），与对局 match_key 相同时视为同场。
pub fn scan_replays(c: &Connection, dir: &std::path::Path) -> rusqlite::Result<usize> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Ok(0) };
    let mut n = 0;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()).map(|x| x.eq_ignore_ascii_case("vrf")) != Some(true) {
            continue;
        }
        let path = p.to_string_lossy().to_string();
        let m = e.metadata().ok();
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        c.execute(
            "INSERT INTO replays(id, path, path_key, match_key, size, mtime_ms) VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(path_key) DO UPDATE SET size=excluded.size, mtime_ms=excluded.mtime_ms, online=1",
            params![
                format!("r{:x}", crate::scan::fxhash(&path_key(&path))),
                path,
                path_key(&path),
                stem,
                m.as_ref().map(|m| m.len() as i64),
                m.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64)
            ],
        )?;
        n += 1;
    }
    Ok(n)
}
