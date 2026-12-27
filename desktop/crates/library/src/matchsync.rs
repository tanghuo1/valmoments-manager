//! 对局关联：来源记录（MatchSource 输出）与视频文件的增量合并。
//!
//! - 录像先到 → 未关联素材；记录先到 → 待匹配记录。以稳定 record_id 和明确文件映射合并。
//! - 对局键 (account_id, 规范化 match_id)；缺账号或空 match_id 不聚合，进入待确认。
//! - 记录写入、去重凭据（record_id + revision）和来源游标在同一事务提交；旧修订不覆盖新字段。
//! - 人工值（annotations）独立存储，任何同步都不改动。

use crate::db::now_ms;
use crate::paths::{file_name, path_key};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceRecord {
    pub record_id: String,
    pub revision: i64,
    pub account_id: Option<String>,
    pub match_id: Option<String>,
    /// 明确的文件映射（来源记录里的视频路径）。
    pub video_path: Option<String>,
    pub time_ms: Option<i64>,
    pub source: String,
    pub agent: Option<String>,
    pub map: Option<String>,
    pub mode: Option<String>,
    pub score: Option<String>,
    pub kda: Option<String>,
    /// None 未知 / Some(false) 负 / Some(true) 胜
    pub won: Option<bool>,
    pub kills: Option<u8>,
    pub type_name: Option<String>,
    pub is_upload: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct IngestStats {
    pub received: usize,
    pub applied: usize,
    pub skipped_old: usize,
    pub attached: usize,
    pub pending: usize,
}

pub fn normalize_match(m: &str) -> String {
    m.trim().to_lowercase()
}

fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let t = now_ms();
    format!("{prefix}{t:x}{:04x}{:x}", std::process::id() & 0xffff, n)
}

/// 登记视频文件（未关联），返回 clip_id；已存在返回原 ID。随后尝试合并待匹配记录。
pub fn register_file(c: &Connection, path: &str, source_id: Option<&str>, size: i64, mtime_ms: i64) -> rusqlite::Result<String> {
    let key = path_key(path);
    if let Some(id) = c.query_row("SELECT id FROM clips WHERE path_key=?1", params![key], |r| r.get::<_, String>(0)).optional()? {
        return Ok(id);
    }
    let id = new_id("c");
    // 用保存点，既能单独调用也能嵌在外层事务里
    c.execute_batch("SAVEPOINT vm_register")?;
    let r = (|| -> rusqlite::Result<()> {
        c.execute(
        "INSERT INTO clips(id, source_id, path, path_key, file_name, size, mtime_ms, time_ms, time_source, created_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'mtime',?9)",
        params![id, source_id, path, key, file_name(path), size, mtime_ms, if mtime_ms > 0 { Some(mtime_ms) } else { None }, now_ms()],
    )?;
        reconcile(c)?;
        Ok(())
    })();
    match r {
        Ok(()) => c.execute_batch("RELEASE vm_register")?,
        Err(e) => {
            c.execute_batch("ROLLBACK TO vm_register; RELEASE vm_register")?;
            return Err(e);
        }
    }
    Ok(id)
}

fn ensure_account(tx: &Connection, id: &str) -> rusqlite::Result<()> {
    tx.execute("INSERT OR IGNORE INTO accounts(id, alias, origin) VALUES(?1, ?1, 'source')", params![id])?;
    Ok(())
}

pub fn rename_account(c: &Connection, id: &str, alias: &str) -> rusqlite::Result<usize> {
    c.execute("UPDATE accounts SET alias=?2 WHERE id=?1", params![id, alias])
}

/// 尝试把一条记录关联到文件；返回 (状态, 原因)。
fn resolve(tx: &Connection, rec: &SourceRecord) -> rusqlite::Result<(&'static str, Option<String>, Option<String>)> {
    let Some(acc) = rec.account_id.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(("pending", Some("缺少账号归属".into()), None));
    };
    let Some(mid) = rec.match_id.as_deref().filter(|s| !s.trim().is_empty()) else {
        return Ok(("pending", Some("对局标识为空".into()), None));
    };
    let Some(vp) = rec.video_path.as_deref() else {
        return Ok(("pending", Some("缺少文件映射".into()), None));
    };
    let key = path_key(vp);
    let Some(clip) = tx.query_row("SELECT id FROM clips WHERE path_key=?1", params![key], |r| r.get::<_, String>(0)).optional()? else {
        return Ok(("pending", Some("视频文件尚未出现".into()), None));
    };
    // 该记录原先关联的素材已被同路径的新文件取代 → 不把旧对局信息继承给新文件
    let prev: Option<String> = tx
        .query_row("SELECT clip_id FROM records WHERE source=?1 AND record_id=?2", params![rec.source, rec.record_id], |r| r.get(0))
        .optional()?
        .flatten();
    if let Some(prev) = prev.filter(|p| p != &clip) {
        let superseded: bool = tx
            .query_row("SELECT superseded_by IS NOT NULL FROM clips WHERE id=?1", params![prev], |r| r.get(0))
            .optional()?
            .unwrap_or(false);
        if superseded {
            return Ok(("pending", Some("原视频已被同路径的另一个文件替换，待确认".into()), None));
        }
    }
    // 冲突：同一文件已被另一条记录以不同归属关联
    let other: Option<(String, String, String)> = tx
        .query_row(
            "SELECT cm.record_id, m.account_id, m.match_key FROM clip_matches cm JOIN matches m ON m.id=cm.match_id WHERE cm.clip_id=?1",
            params![clip],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((rid, oa, om)) = other {
        if rid != rec.record_id && (oa != acc || om != normalize_match(mid)) {
            return Ok(("pending", Some(format!("文件已归属另一对局（记录 {rid}），待确认")), Some(clip)));
        }
    }
    ensure_account(tx, acc)?;
    let mk = normalize_match(mid);
    tx.execute(
        "INSERT INTO matches(account_id, match_key, raw_match_id, agent, map, mode, score, kda, won, time_ms, source) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
         ON CONFLICT(account_id, match_key) DO UPDATE SET
           agent=COALESCE(excluded.agent, agent), map=COALESCE(excluded.map, map), mode=COALESCE(excluded.mode, mode),
           score=COALESCE(excluded.score, score), kda=COALESCE(excluded.kda, kda), won=COALESCE(excluded.won, won),
           time_ms=COALESCE(excluded.time_ms, time_ms), source=excluded.source",
        params![acc, mk, mid, rec.agent, rec.map, rec.mode, rec.score, rec.kda, rec.won.map(|b| b as i64), rec.time_ms.filter(|t| *t > 0), rec.source],
    )?;
    let match_row: i64 = tx.query_row("SELECT id FROM matches WHERE account_id=?1 AND match_key=?2", params![acc, mk], |r| r.get(0))?;
    tx.execute(
        "INSERT INTO clip_matches(clip_id, match_id, source, record_id, type_name, kills_auto, is_upload, evidence) VALUES(?1,?2,?3,?4,?5,?6,?7,'来源记录的视频路径与文件一致')
         ON CONFLICT(clip_id) DO UPDATE SET match_id=excluded.match_id, record_id=excluded.record_id, source=excluded.source,
           type_name=COALESCE(excluded.type_name, type_name), kills_auto=COALESCE(excluded.kills_auto, kills_auto), is_upload=COALESCE(excluded.is_upload, is_upload)",
        params![clip, match_row, rec.source, rec.record_id, rec.type_name, rec.kills.map(|k| k as i64), rec.is_upload.map(|b| b as i64)],
    )?;
    if let Some(t) = rec.time_ms.filter(|t| *t > 0) {
        tx.execute("UPDATE clips SET time_ms=?2, time_source='record' WHERE id=?1", params![clip, t])?;
    }
    Ok(("attached", None, Some(clip)))
}

/// 重新尝试所有待匹配记录（新文件出现、重连时调用）。
pub fn reconcile(tx: &Connection) -> rusqlite::Result<usize> {
    let mut st = tx.prepare("SELECT data_json FROM records WHERE status='pending'")?;
    let recs: Vec<SourceRecord> =
        st.query_map([], |r| r.get::<_, String>(0))?.filter_map(|r| r.ok()).filter_map(|j| serde_json::from_str(&j).ok()).collect();
    drop(st);
    let mut n = 0;
    for rec in recs {
        let (status, reason, clip) = resolve(tx, &rec)?;
        if status == "attached" {
            n += 1;
        }
        tx.execute(
            "UPDATE records SET status=?3, pending_reason=?4, clip_id=COALESCE(?5, clip_id), updated_ms=?6 WHERE source=?1 AND record_id=?2",
            params![rec.source, rec.record_id, status, reason, clip, now_ms()],
        )?;
    }
    Ok(n)
}

fn cursor_newer(new: &str, old: Option<&str>) -> bool {
    match old {
        None => true,
        Some(o) => match (new.parse::<i64>(), o.parse::<i64>()) {
            (Ok(a), Ok(b)) => a > b,
            _ => new > o,
        },
    }
}

/// 同一修订（或旧数据没有修订号）再次到达时：只把原来为空的字段补上，已有字段不覆盖。
/// 返回 Some(合并结果) 表示有可补充的字段。
fn supplement(old: &SourceRecord, new: &SourceRecord) -> Option<SourceRecord> {
    let mut m = old.clone();
    let mut changed = false;
    macro_rules! fill {
        ($($f:ident),*) => {$(
            if m.$f.is_none() && new.$f.is_some() {
                m.$f = new.$f.clone();
                changed = true;
            }
        )*};
    }
    fill!(account_id, match_id, video_path, time_ms, agent, map, mode, score, kda, won, kills, type_name, is_upload);
    changed.then_some(m)
}

/// 一次事务合并一批记录并推进游标。`before_commit` 返回 Err 时整批回滚（测试中断用）。
pub fn ingest(
    c: &Connection,
    source: &str,
    cursor: &str,
    records: &[SourceRecord],
    before_commit: Option<&dyn Fn() -> Result<(), String>>,
) -> Result<IngestStats, String> {
    let tx = c.unchecked_transaction().map_err(|e| e.to_string())?;
    let stats = ingest_tx(&tx, source, cursor, records)?;
    if let Some(h) = before_commit {
        h()?; // Err → tx 丢弃即回滚
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(stats)
}

/// 在调用方已开启的事务里合并（迁移时与清单写入同一事务提交）。
pub fn ingest_tx(tx: &Connection, source: &str, cursor: &str, records: &[SourceRecord]) -> Result<IngestStats, String> {
    let mut stats = IngestStats { received: records.len(), ..Default::default() };
    for rec in records {
        let old: Option<(i64, String)> = tx
            .query_row("SELECT revision, data_json FROM records WHERE source=?1 AND record_id=?2", params![source, rec.record_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(|e| e.to_string())?;
        let mut rec = rec.clone();
        rec.source = source.to_string();
        if let Some((orev, ojson)) = &old {
            if *orev > rec.revision {
                stats.skipped_old += 1;
                continue;
            }
            if *orev == rec.revision {
                // 同修订：只补空字段（例如旧清单缺账号，补齐后重导）
                let Ok(o) = serde_json::from_str::<SourceRecord>(ojson) else {
                    stats.skipped_old += 1;
                    continue;
                };
                match supplement(&o, &rec) {
                    Some(m) => rec = m,
                    None => {
                        stats.skipped_old += 1;
                        continue;
                    }
                }
            }
        }
        let (status, reason, clip) = resolve(tx, &rec).map_err(|e| e.to_string())?;
        let json = serde_json::to_string(&rec).unwrap();
        tx.execute(
            "INSERT INTO records(source, record_id, revision, account_id, raw_match_id, video_key, data_json, status, pending_reason, clip_id, updated_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(source, record_id) DO UPDATE SET revision=excluded.revision, account_id=excluded.account_id, raw_match_id=excluded.raw_match_id,
               video_key=excluded.video_key, data_json=excluded.data_json, status=excluded.status, pending_reason=excluded.pending_reason,
               clip_id=COALESCE(excluded.clip_id, clip_id), updated_ms=excluded.updated_ms",
            params![source, rec.record_id, rec.revision, rec.account_id, rec.match_id, rec.video_path.as_deref().map(path_key), json, status, reason, clip, now_ms()],
        )
        .map_err(|e| e.to_string())?;
        stats.applied += 1;
        if status == "attached" {
            stats.attached += 1;
        } else {
            stats.pending += 1;
        }
    }
    let old_cursor: Option<String> = tx
        .query_row("SELECT cursor FROM source_cursors WHERE source=?1", params![source], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if cursor_newer(cursor, old_cursor.as_deref()) {
        tx.execute(
            "INSERT INTO source_cursors(source, cursor, last_ok_ms) VALUES(?1,?2,?3) ON CONFLICT(source) DO UPDATE SET cursor=excluded.cursor, last_ok_ms=excluded.last_ok_ms, last_error=NULL",
            params![source, cursor, now_ms()],
        )
        .map_err(|e| e.to_string())?;
    } else {
        tx.execute("UPDATE source_cursors SET last_ok_ms=?2, last_error=NULL WHERE source=?1", params![source, now_ms()])
            .map_err(|e| e.to_string())?;
    }
    Ok(stats)
}

/// 来源失效：记录失败原因，保留已有元数据。
pub fn record_source_error(c: &Connection, source: &str, err: &str) -> rusqlite::Result<()> {
    c.execute(
        "INSERT INTO source_cursors(source, cursor, last_error, last_error_ms) VALUES(?1,'',?2,?3)
         ON CONFLICT(source) DO UPDATE SET last_error=excluded.last_error, last_error_ms=excluded.last_error_ms",
        params![source, err, now_ms()],
    )?;
    Ok(())
}

pub fn cursor(c: &Connection, source: &str) -> Option<String> {
    c.query_row("SELECT cursor FROM source_cursors WHERE source=?1", params![source], |r| r.get(0)).ok()
}
