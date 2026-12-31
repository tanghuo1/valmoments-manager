//! 任务记录的持久化与重启恢复（原在 main.rs 内联；第七轮 C 抽出，供命令层导出链路测试走同一套代码）。

use serde_json::json;
use std::path::Path;
use std::sync::Mutex;

/// 每次状态变化写一行 jobs 表（独立连接，避免与主连接争锁）。
pub fn persist(db_path: &Path) -> vm_jobs::Persist {
    let conn_persist = rusqlite::Connection::open(db_path).ok().map(Mutex::new);
    Box::new(move |s: &vm_jobs::JobSnapshot| {
        if let Some(c) = &conn_persist {
            let c = c.lock().unwrap();
            let _ = c.execute(
                "INSERT INTO jobs(id, kind, state, request_key, request_json, result_json, error_json, progress, created_ms, updated_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                 ON CONFLICT(id) DO UPDATE SET state=excluded.state, result_json=excluded.result_json, error_json=excluded.error_json, progress=excluded.progress, updated_ms=excluded.updated_ms",
                rusqlite::params![
                    s.id,
                    s.kind,
                    serde_json::to_string(&s.state).unwrap().trim_matches('"'),
                    s.request_key.as_ref().map(|k| format!("{k}#{}", s.id)),
                    serde_json::to_string(&s.request).unwrap(),
                    s.result.as_ref().map(|v| v.to_string()),
                    s.error.as_ref().map(|e| serde_json::to_string(e).unwrap()),
                    s.progress,
                    s.created_ms,
                    s.updated_ms
                ],
            );
        }
    })
}

/// 读上次的导出记录（最近 30 条），交给 Queue::restore：未完成的标为中断（可重试）。
pub fn load_exports(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<vm_jobs::JobSnapshot>> {
    let mut s = conn.prepare(
        "SELECT id, kind, state, request_json, created_ms, updated_ms, result_json, error_json FROM jobs WHERE kind='export' ORDER BY created_ms DESC LIMIT 30",
    )?;
    let v = s
        .query_map([], |r| {
            Ok(vm_jobs::JobSnapshot {
                id: r.get(0)?,
                kind: r.get(1)?,
                lane: vm_jobs::Lane::Export,
                state: serde_json::from_value(json!(r.get::<_, String>(2)?)).unwrap_or(vm_jobs::State::Interrupted),
                progress: 0.0,
                request: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                request_key: None,
                // 第七轮 C：重开后历史里仍能看到成片位置与失败原因（旧版本不读这两列，行为不变）
                result: r.get::<_, Option<String>>(6)?.and_then(|x| serde_json::from_str(&x).ok()),
                error: r.get::<_, Option<String>>(7)?.and_then(|x| serde_json::from_str(&x).ok()),
                retry_of: None,
                seq: 0,
                created_ms: r.get(4)?,
                updated_ms: r.get(5)?,
            })
        })?
        .flatten()
        .collect();
    Ok(v)
}
