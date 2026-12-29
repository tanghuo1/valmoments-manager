//! MATCH-02 / MATCH-03 真机新录像取证工具（不进安装包）。
//!
//! `watch`：先记录基线（已有 ACLOS 记录、库内素材数），然后每 2 秒轮询，直到出现新的录像记录并被应用关联：
//!   - 真值：本工具独立解密 ACLOS 本地库得到的字段（不读应用的关联结果）；
//!   - 实际：应用独立资料目录里 library.sqlite 中的关联结果（只读打开）；
//!   - 三个时点：录像文件写完稳定、来源记录可读、库内出现完整关联（界面在库变化事件后刷新，作为「界面可见」的下界）。
//!   两侧就绪后 60 秒内字段一致才判通过。没有新录像时判 NOT_RUN，不用任何预置清单代替。
//! `recheck`：接续 watch 的结果，在重启、重复同步、断开并恢复来源后核对 ID 不变、无重复、收藏与手动几杀 0 仍在。

use crate::report::Report;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use vm_library::matchsync::SourceRecord;
use vm_library::paths::path_key;

fn now_ms() -> i64 {
    vm_library::db::now_ms()
}

fn open_ro(profile: &Path) -> Option<Connection> {
    Connection::open_with_flags(profile.join("library.sqlite"), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()
}

fn mask(s: &str) -> String {
    use std::fmt::Write;
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let mut o = String::new();
    let _ = write!(o, "{:08x}", h as u32);
    o
}

/// 应用库里某个视频文件当前的关联结果。
fn actual(c: &Connection, video: &str) -> Option<Value> {
    c.query_row(
        "SELECT cl.id, m.agent, m.map, m.won, cm.kills_auto, cm.type_name, m.account_id, m.match_key, m.id
         FROM clips cl JOIN clip_matches cm ON cm.clip_id=cl.id JOIN matches m ON m.id=cm.match_id WHERE cl.path_key=?1",
        params![path_key(video)],
        |r| {
            Ok(json!({"clip_id": r.get::<_, String>(0)?, "agent": r.get::<_, Option<String>>(1)?, "map": r.get::<_, Option<String>>(2)?,
                "won": r.get::<_, Option<i64>>(3)?.map(|w| w != 0), "kills": r.get::<_, Option<i64>>(4)?, "type_name": r.get::<_, Option<String>>(5)?,
                "account": r.get::<_, String>(6)?, "match_key": r.get::<_, String>(7)?, "match_row": r.get::<_, i64>(8)?}))
        },
    )
    .optional()
    .ok()
    .flatten()
}

fn expected(r: &SourceRecord) -> Value {
    json!({"agent": r.agent, "map": r.map, "won": r.won, "kills": r.kills.map(|k| k as i64), "type_name": r.type_name,
        "account": r.account_id, "match_key": r.match_id.as_deref().map(vm_library::matchsync::normalize_match)})
}

fn file_stable(p: &str) -> Option<(u64, i64)> {
    let m = std::fs::metadata(p).ok()?;
    let mt = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64;
    Some((m.len(), mt))
}

pub fn watch(profile: &Path, out: &Path, timeout_min: u64, rep: &mut Report) -> Value {
    let dirs = vm_library::aclos::default_dirs();
    let base = vm_library::aclos::poll(&dirs);
    let known: BTreeSet<String> = base.records.iter().map(|r| r.record_id.clone()).collect();
    let base_clips: i64 = open_ro(profile).and_then(|c| c.query_row("SELECT count(*) FROM clips", [], |r| r.get(0)).ok()).unwrap_or(-1);
    println!("基线：来源记录 {} 条，库内素材 {base_clips} 条。现在请正常打一局并等待录像生成（最长 {timeout_min} 分钟）。", known.len());
    let started = now_ms();
    let mut t_video: BTreeMap<String, i64> = BTreeMap::new();
    let mut t_record: BTreeMap<String, i64> = BTreeMap::new();
    let mut t_lib: BTreeMap<String, i64> = BTreeMap::new();
    let mut last_size: BTreeMap<String, (u64, i64)> = BTreeMap::new();
    let mut recs: BTreeMap<String, SourceRecord> = BTreeMap::new();
    let mut acts: BTreeMap<String, Value> = BTreeMap::new();
    let deadline = started + timeout_min as i64 * 60_000;
    let mut settle_until: Option<i64> = None;
    while now_ms() < deadline {
        let now = now_ms();
        let p = vm_library::aclos::poll(&dirs);
        for r in p.records.iter().filter(|r| !known.contains(&r.record_id)) {
            t_record.entry(r.record_id.clone()).or_insert(now);
            recs.insert(r.record_id.clone(), r.clone());
        }
        for (rid, r) in &recs {
            let Some(vp) = r.video_path.as_deref() else { continue };
            if let Some(cur) = file_stable(vp) {
                // 写完：连续两次大小与修改时间不变，且距修改已超过 8 秒
                if last_size.get(rid) == Some(&cur) && now - cur.1 >= 8_000 {
                    t_video.entry(rid.clone()).or_insert(now);
                }
                last_size.insert(rid.clone(), cur);
            }
            if let Some(c) = open_ro(profile) {
                if let Some(a) = actual(&c, vp) {
                    t_lib.entry(rid.clone()).or_insert(now);
                    acts.insert(rid.clone(), a);
                }
            }
        }
        let all_done = !recs.is_empty() && recs.keys().all(|k| t_lib.contains_key(k) && t_video.contains_key(k));
        if all_done {
            // 再观察 20 秒，收集同场的后续片段
            let s = *settle_until.get_or_insert(now + 20_000);
            if now >= s {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    let mut rows = Vec::new();
    let mut field_bad = Vec::new();
    let mut late = Vec::new();
    for (rid, r) in &recs {
        let exp = expected(r);
        let act = acts.get(rid).cloned().unwrap_or(Value::Null);
        let mut diff = Vec::new();
        for k in ["agent", "map", "won", "kills", "type_name", "account", "match_key"] {
            if act.is_null() || exp[k] != act[k] {
                diff.push(k);
            }
        }
        let ready = t_video.get(rid).copied().max(t_record.get(rid).copied());
        let lat = match (ready, t_lib.get(rid)) {
            (Some(a), Some(b)) => Some((b - a).max(0)),
            _ => None,
        };
        if !diff.is_empty() {
            field_bad.push(format!("{}：{}", mask(rid), diff.join("/")));
        }
        if lat.map_or(true, |l| l > 60_000) {
            late.push(format!("{}：{}", mask(rid), lat.map_or("未关联".into(), |l| format!("{} ms", l))));
        }
        let anon = |v: &Value| {
            let mut v = v.clone();
            if let Some(a) = v.get("account").and_then(|x| x.as_str()).map(mask) {
                v["account"] = json!(a);
            }
            if let Some(a) = v.get("match_key").and_then(|x| x.as_str()).map(mask) {
                v["match_key"] = json!(a);
            }
            v
        };
        rows.push(json!({"record": mask(rid), "clip_id": act["clip_id"], "video": r.video_path.as_deref().map(vm_library::paths::file_name),
            "t_video_done_ms": t_video.get(rid).map(|t| t - started), "t_record_ms": t_record.get(rid).map(|t| t - started),
            "t_library_ms": t_lib.get(rid).map(|t| t - started), "latency_ms": lat, "expected": anon(&exp), "actual": anon(&act), "diff": diff}));
    }
    // 同场多片：来源中同一 (账号, 对局) 的片段在库里必须归同一对局行
    let mut groups: BTreeMap<(String, String), BTreeSet<i64>> = BTreeMap::new();
    for (rid, r) in &recs {
        if let (Some(a), Some(m), Some(act)) = (&r.account_id, &r.match_id, acts.get(rid)) {
            groups.entry((a.clone(), m.clone())).or_default().insert(act["match_row"].as_i64().unwrap_or(-1));
        }
    }
    let multi = groups.values().filter(|s| s.len() > 1).count();
    let res = json!({"started_ms": started, "baseline_records": known.len(), "baseline_clips": base_clips, "new_records": rows.len(),
        "rows": rows, "groups": groups.len(), "aclos_errors": base.errors});
    std::fs::create_dir_all(out).ok();
    std::fs::write(out.join("livematch.json"), serde_json::to_string_pretty(&res).unwrap()).ok();
    if recs.is_empty() {
        for id in ["MATCH-02.fields", "MATCH-02.latency", "MATCH-02.same_match"] {
            rep.cases.push(crate::report::Case {
                id: id.into(),
                status: "NOT_RUN".into(),
                expected: "真机新增一局后自动关联".into(),
                actual: format!("{timeout_min} 分钟内没有出现新的录像记录"),
                evidence: "livematch.json".into(),
                reason: "需要真实游戏录制；不使用预置清单代替".into(),
                kind: "live".into(),
                metrics: None,
            });
        }
        return res;
    }
    rep.check_kind(
        "MATCH-02.fields",
        field_bad.is_empty(),
        "英雄、地图、胜负、击杀、类型、账号、对局与独立解密的来源记录一致",
        if field_bad.is_empty() { format!("{} 段全部一致", recs.len()) } else { field_bad.join("；") },
        "livematch.json",
        "live",
    );
    rep.check_kind(
        "MATCH-02.latency",
        late.is_empty(),
        "录像写完且记录可读后 60 秒内出现在库中",
        if late.is_empty() { "全部 ≤60 秒".into() } else { late.join("；") },
        "livematch.json",
        "live",
    );
    rep.check_kind(
        "MATCH-02.same_match",
        multi == 0,
        "同场多段归入同一对局",
        format!("{} 个对局，{} 个对局被拆开；本局片段数 {}", groups.len(), multi, recs.len()),
        "livematch.json",
        "live",
    );
    res
}

/// MATCH-03：重启 / 重复同步 / 断开恢复后复核（用户已按步骤在界面里收藏第一段并把手动几杀设为 0）。
pub fn recheck(profile: &Path, out: &Path, rep: &mut Report) {
    let prev: Value = std::fs::read(out.join("livematch.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let rows = prev["rows"].as_array().cloned().unwrap_or_default();
    let Some(c) = open_ro(profile) else {
        rep.blocked("MATCH-03", "无法只读打开测试资料目录里的 library.sqlite");
        return;
    };
    if rows.is_empty() {
        rep.cases.push(crate::report::Case {
            id: "MATCH-03".into(),
            status: "NOT_RUN".into(),
            expected: "接续 MATCH-02".into(),
            actual: "没有 MATCH-02 的结果".into(),
            evidence: String::new(),
            reason: "先完成 MATCH-02".into(),
            kind: "live".into(),
            metrics: None,
        });
        return;
    }
    let mut bad = Vec::new();
    for r in &rows {
        let Some(id) = r["clip_id"].as_str() else { continue };
        let exists: bool = c.query_row("SELECT count(*) FROM clips WHERE id=?1", params![id], |x| x.get::<_, i64>(0)).unwrap_or(0) == 1;
        if !exists {
            bad.push(format!("{id} 不见了"));
        }
    }
    let dup: i64 = c
        .query_row("SELECT count(*) FROM (SELECT path_key FROM clips GROUP BY path_key HAVING count(*) > 1)", [], |x| x.get(0))
        .unwrap_or(0);
    if dup > 0 {
        bad.push(format!("{dup} 个路径重复"));
    }
    let first = rows.iter().find_map(|r| r["clip_id"].as_str()).unwrap_or("");
    let ann: Option<(i64, Option<i64>)> = c
        .query_row("SELECT favorite, kills_override FROM annotations WHERE clip_id=?1", params![first], |x| Ok((x.get(0)?, x.get(1)?)))
        .optional()
        .ok()
        .flatten();
    if ann != Some((1, Some(0))) {
        bad.push(format!("第一段的收藏/手动几杀不是 (1, 0)：{ann:?}"));
    }
    let cur: Option<(Option<i64>, Option<String>)> = c
        .query_row("SELECT last_ok_ms, last_error FROM source_cursors WHERE source='aclos'", [], |x| Ok((x.get(0)?, x.get(1)?)))
        .optional()
        .ok()
        .flatten();
    rep.check_kind(
        "MATCH-03",
        bad.is_empty(),
        "重启、重复同步、断开恢复后：ID 不变、无重复、收藏与手动几杀 0 仍在",
        format!(
            "{}；来源最后成功 {:?}，最后错误 {:?}",
            if bad.is_empty() { "全部保持".into() } else { bad.join("；") },
            cur.as_ref().and_then(|x| x.0),
            cur.and_then(|x| x.1)
        ),
        "livematch.json",
        "live",
    );
}

pub fn profile_arg(s: &str) -> PathBuf {
    PathBuf::from(s)
}
