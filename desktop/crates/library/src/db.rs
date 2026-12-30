//! SQLite：外键 + WAL，单写入连接、短事务。迁移前做一致性备份（含未检查点的 WAL 数据），失败还原。

use rusqlite::{params, Connection, OpenFlags};
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: i64 = 2;

const V1: &str = r#"
CREATE TABLE sources (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,              -- clip_dir / replay_dir
  root TEXT NOT NULL,
  root_key TEXT NOT NULL UNIQUE,
  origin TEXT NOT NULL,            -- manual / auto / legacy
  online INTEGER NOT NULL DEFAULT 1,
  scan_gen INTEGER NOT NULL DEFAULT 0,
  last_ok_ms INTEGER,
  last_error TEXT
);
CREATE TABLE clips (
  id TEXT PRIMARY KEY,
  source_id TEXT REFERENCES sources(id) ON DELETE SET NULL,
  path TEXT NOT NULL,
  path_key TEXT NOT NULL UNIQUE,
  file_name TEXT NOT NULL,
  volume_id TEXT,
  file_id TEXT,
  size INTEGER NOT NULL DEFAULT 0,
  mtime_ms INTEGER NOT NULL DEFAULT 0,
  media_version INTEGER NOT NULL DEFAULT 1,
  status TEXT NOT NULL DEFAULT 'ok',      -- ok / offline / recording / probe_failed / unsupported
  offline_reason TEXT,
  kind TEXT NOT NULL DEFAULT 'game',      -- game / export / unknown
  duration_ms INTEGER,
  width INTEGER, height INTEGER,
  fps_num INTEGER, fps_den INTEGER,
  codec TEXT,
  probe_json TEXT,
  probe_version INTEGER,
  time_ms INTEGER,                        -- 原始时间，0/NULL = 未知
  time_source TEXT,                       -- record / mtime / legacy
  name_kills INTEGER NOT NULL DEFAULT 0,  -- 文件名推断（仅辅助）
  seen_gen INTEGER NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL
);
CREATE INDEX clips_time ON clips(time_ms);
CREATE INDEX clips_file ON clips(volume_id, file_id);
CREATE TABLE accounts (
  id TEXT PRIMARY KEY,
  alias TEXT NOT NULL,
  origin TEXT NOT NULL
);
CREATE TABLE matches (
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  match_key TEXT NOT NULL,                -- 规范化 match_id（小写去空白）
  raw_match_id TEXT NOT NULL,
  agent TEXT, map TEXT, mode TEXT, score TEXT, kda TEXT,
  won INTEGER,                            -- NULL 未知 / 0 负 / 1 胜
  time_ms INTEGER,
  source TEXT,
  UNIQUE(account_id, match_key)
);
CREATE INDEX matches_time ON matches(time_ms);
CREATE TABLE records (
  source TEXT NOT NULL,
  record_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  account_id TEXT,
  raw_match_id TEXT,
  video_key TEXT,                         -- 规范化视频路径（明确文件映射）
  data_json TEXT NOT NULL,
  status TEXT NOT NULL,                   -- attached / pending
  pending_reason TEXT,
  clip_id TEXT REFERENCES clips(id) ON DELETE SET NULL,
  updated_ms INTEGER NOT NULL,
  PRIMARY KEY(source, record_id)
);
CREATE INDEX records_video ON records(video_key);
CREATE TABLE clip_matches (
  clip_id TEXT PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
  match_id INTEGER NOT NULL REFERENCES matches(id),
  source TEXT NOT NULL,
  record_id TEXT NOT NULL,
  type_name TEXT,
  kills_auto INTEGER,
  is_upload INTEGER,
  evidence TEXT NOT NULL
);
CREATE INDEX clip_matches_match ON clip_matches(match_id);
CREATE TABLE source_cursors (
  source TEXT PRIMARY KEY,
  cursor TEXT NOT NULL,
  last_ok_ms INTEGER,
  last_error TEXT,
  last_error_ms INTEGER
);
CREATE TABLE annotations (
  clip_id TEXT PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
  favorite INTEGER NOT NULL DEFAULT 0,
  kills_override INTEGER,                 -- NULL = 用自动值；0 是有效手工值
  anchor_ms INTEGER,
  anchor_source TEXT,
  note TEXT,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
CREATE TABLE clip_tags (
  clip_id TEXT NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
  tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  PRIMARY KEY(clip_id, tag_id)
);
CREATE TABLE replays (
  id TEXT PRIMARY KEY,
  path TEXT NOT NULL,
  path_key TEXT NOT NULL UNIQUE,
  match_key TEXT,
  size INTEGER, mtime_ms INTEGER,
  online INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE outputs (
  path_key TEXT PRIMARY KEY,
  path TEXT NOT NULL,
  kind TEXT NOT NULL,                     -- export / proxy / temp
  job_id TEXT,
  created_ms INTEGER NOT NULL
);
CREATE TABLE jobs (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  state TEXT NOT NULL,
  request_key TEXT UNIQUE,
  request_json TEXT NOT NULL,
  result_json TEXT,
  error_json TEXT,
  progress REAL NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE cache_entries (
  key TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  path TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  clip_id TEXT,
  last_used_ms INTEGER NOT NULL
);
CREATE TABLE projects (
  id TEXT PRIMARY KEY,
  path TEXT NOT NULL,
  name TEXT,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE import_runs (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  started_ms INTEGER NOT NULL,
  finished_ms INTEGER,
  manifest_hash TEXT,
  stats_json TEXT
);
CREATE TABLE legacy_map (
  run_id TEXT NOT NULL,
  old_key TEXT NOT NULL,
  clip_id TEXT,
  status TEXT NOT NULL,                   -- new / reused / conflict / missing
  PRIMARY KEY(run_id, old_key)
);
CREATE TABLE events (
  id INTEGER PRIMARY KEY,
  clip_id TEXT NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
  source_pts TEXT NOT NULL,
  category TEXT NOT NULL,
  confidence REAL NOT NULL,
  origin TEXT NOT NULL,
  model_version TEXT,
  source_version INTEGER,
  evidence TEXT
);
CREATE TABLE prefs (key TEXT PRIMARY KEY, value TEXT NOT NULL);
"#;

/// v2：内容签名（区分同路径换文件与原地续录）、被替换记录指向新记录、导入行号。
const V2: &str = r#"
ALTER TABLE clips ADD COLUMN content_sig TEXT;
ALTER TABLE clips ADD COLUMN superseded_by TEXT;
"#;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("数据库错误：{0}")]
    Sql(#[from] rusqlite::Error),
    #[error("数据库版本 {0} 高于本程序支持的 {SCHEMA_VERSION}")]
    Newer(i64),
    #[error("文件错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn configure(c: &Connection) -> rusqlite::Result<()> {
    c.pragma_update(None, "journal_mode", "WAL")?;
    c.pragma_update(None, "foreign_keys", "ON")?;
    c.pragma_update(None, "synchronous", "NORMAL")?;
    c.pragma_update(None, "busy_timeout", 5000)?;
    Ok(())
}

pub fn user_version(c: &Connection) -> rusqlite::Result<i64> {
    c.query_row("PRAGMA user_version", [], |r| r.get(0))
}

/// 迁移函数表：index i 把版本 i 升到 i+1。
type Migration = fn(&Connection) -> rusqlite::Result<()>;
const MIGRATIONS: &[Migration] = &[|c| c.execute_batch(V1), |c| c.execute_batch(V2)];

/// 打开（必要时创建/迁移）数据库。`fail_at` 仅测试用，模拟迁移中断。
pub fn open(path: &Path) -> Result<Connection, DbError> {
    open_with(path, None)
}

pub fn open_with(path: &Path, fail_at: Option<i64>) -> Result<Connection, DbError> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE)?;
    configure(&c)?;
    let v = user_version(&c)?;
    if v > SCHEMA_VERSION {
        return Err(DbError::Newer(v));
    }
    if v == SCHEMA_VERSION {
        return Ok(c);
    }
    // 迁移前一致性备份（backup API 读取的是含 WAL 的一致快照）
    let backup: Option<PathBuf> = if v > 0 {
        let b = path.with_extension(format!("bak-v{v}"));
        let _ = std::fs::remove_file(&b);
        {
            let mut dst = Connection::open(&b)?;
            let bk = rusqlite::backup::Backup::new(&c, &mut dst)?;
            bk.run_to_completion(256, std::time::Duration::from_millis(0), None)?;
        }
        Some(b)
    } else {
        None
    };
    let r: Result<(), DbError> = (|| {
        for ver in v..SCHEMA_VERSION {
            let tx = c.unchecked_transaction()?;
            MIGRATIONS[ver as usize](&tx)?;
            if fail_at == Some(ver + 1) {
                return Err(DbError::Other(format!("模拟迁移到 v{} 中断", ver + 1)));
            }
            tx.pragma_update(None, "user_version", ver + 1)?;
            tx.commit()?;
        }
        Ok(())
    })();
    if let Err(e) = r {
        // 事务未提交即回滚；若已有备份则整体还原，禁止留下半迁移库
        if let Some(b) = &backup {
            let src = Connection::open(b)?;
            let mut dst = Connection::open(path)?;
            let bk = rusqlite::backup::Backup::new(&src, &mut dst)?;
            bk.run_to_completion(256, std::time::Duration::from_millis(0), None)?;
        }
        return Err(e);
    }
    Ok(c)
}

pub fn get_pref(c: &Connection, key: &str) -> Option<String> {
    c.query_row("SELECT value FROM prefs WHERE key=?1", params![key], |r| r.get(0)).ok()
}
pub fn set_pref(c: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    c.execute("INSERT INTO prefs(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key, value])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn create_reopen_and_interrupted_migration() {
        let d = std::env::temp_dir().join(format!("vmdb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("库 测试.sqlite");
        // 中断的首次迁移：事务回滚，库仍是 v0，可重试
        assert!(open_with(&p, Some(1)).is_err());
        let c = Connection::open(&p).unwrap();
        assert_eq!(user_version(&c).unwrap(), 0);
        let n: i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE name='clips'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "没有半迁移的表");
        drop(c);
        let c = open(&p).unwrap();
        assert_eq!(user_version(&c).unwrap(), SCHEMA_VERSION);
        set_pref(&c, "x", "1").unwrap();
        drop(c);
        let c = open(&p).unwrap();
        assert_eq!(get_pref(&c, "x").as_deref(), Some("1"));
        c.pragma_update(None, "user_version", 99).unwrap();
        drop(c);
        assert!(matches!(open(&p), Err(DbError::Newer(99))));
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// 在保存点里执行 `f`：成功 RELEASE，失败 ROLLBACK TO + RELEASE（可嵌在外层事务或保存点里）。
/// 用于需要整体成功或整体撤销的多条写入（换片让位 + 登记新行 + 回填关联 + 缓存作废）。
pub fn with_savepoint<T, E: From<rusqlite::Error>>(c: &Connection, name: &str, f: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    c.execute_batch(&format!("SAVEPOINT {name}"))?;
    match f() {
        Ok(v) => {
            c.execute_batch(&format!("RELEASE {name}"))?;
            Ok(v)
        }
        Err(e) => {
            let _ = c.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
            Err(e)
        }
    }
}
