//! MATCH-01：按 match-events.v1.json 顺序投递，逐检查点核对计数、分组、游标与人工值。
//! 这是合成测试适配器，不代表真实来源已验证（真实来源见 MATCH-02/03）。

use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use vm_library::{annotate, db, matchsync};

const EVENTS: &str = include_str!("../../../tests/fixtures/valmoments/match-events.v1.json");

struct Harness {
    path: std::path::PathBuf,
    conn: Connection,
    clip_paths: HashMap<String, String>,
    sent: BTreeMap<i64, Value>,
}

fn rec_of(h: &Harness, data: &Value) -> matchsync::SourceRecord {
    let clip = data["clip"].as_str().unwrap();
    matchsync::SourceRecord {
        record_id: data["record_id"].as_str().unwrap().into(),
        revision: data["revision"].as_i64().unwrap(),
        account_id: data["account_id"].as_str().map(String::from),
        match_id: data["match_id"].as_str().map(String::from),
        video_path: h.clip_paths.get(clip).cloned(),
        time_ms: data["time_ms"].as_i64(),
        source: data["source"].as_str().unwrap_or("demo").into(),
        won: data["won"].as_bool(),
        kills: data["kills"].as_u64().map(|k| k as u8),
        ..Default::default()
    }
}

fn snapshot(h: &Harness) -> (i64, i64, i64, i64, BTreeMap<String, Vec<String>>, i64) {
    let c = &h.conn;
    let cursor = matchsync::cursor(c, "demo").and_then(|s| s.parse().ok()).unwrap_or(0);
    let q = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap() };
    let clips = q("SELECT count(*) FROM clips");
    let attached = q("SELECT count(*) FROM clip_matches");
    let pending = q("SELECT count(*) FROM records WHERE status='pending'");
    let unlinked = q("SELECT count(*) FROM clips WHERE id NOT IN (SELECT clip_id FROM clip_matches)");
    let rev: HashMap<String, String> = h.clip_paths.iter().map(|(k, v)| (vm_library::paths::path_key(v), k.clone())).collect();
    let mut st = c
        .prepare("SELECT m.account_id || '/' || m.match_key, cl.path_key FROM clip_matches cm JOIN matches m ON m.id=cm.match_id JOIN clips cl ON cl.id=cm.clip_id")
        .unwrap();
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap() {
        let (g, pk) = row.unwrap();
        groups.entry(g).or_default().push(rev.get(&pk).cloned().unwrap_or(pk));
    }
    for v in groups.values_mut() {
        v.sort();
    }
    (cursor, clips, attached, pending, groups, unlinked)
}

fn clip_id(h: &Harness, fixture: &str) -> String {
    let pk = vm_library::paths::path_key(&h.clip_paths[fixture]);
    h.conn.query_row("SELECT id FROM clips WHERE path_key=?1", params![pk], |r| r.get(0)).unwrap()
}

#[test]
fn match01_sequential_events() {
    let ev: Value = serde_json::from_str(EVENTS).unwrap();
    let dir = std::env::temp_dir().join(format!("vm-match01-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("测试 库.sqlite");
    // 夹具 clip → 路径（适配器知道；生产系统只用记录里的视频路径）
    let mut clip_paths = HashMap::new();
    for s in ev["steps"].as_array().unwrap() {
        if s["op"] == "file" {
            clip_paths.insert(s["clip"].as_str().unwrap().to_string(), format!("D:/测试录像/{}", s["path"].as_str().unwrap()));
        }
    }
    let mut h = Harness { conn: db::open(&path).unwrap(), path: path.clone(), clip_paths, sent: BTreeMap::new() };
    let mut checked = 0;
    for (i, s) in ev["steps"].as_array().unwrap().iter().enumerate() {
        match s["op"].as_str().unwrap() {
            "file" => {
                matchsync::register_file(&h.conn, &h.clip_paths[s["clip"].as_str().unwrap()], None, 1000, 1).unwrap();
            }
            "record" => {
                let seq = s["seq"].as_i64().unwrap();
                h.sent.insert(seq, s["data"].clone());
                let rec = rec_of(&h, &s["data"]);
                let fault = s["fault"].as_str() == Some("before_commit");
                let hook = || -> Result<(), String> { Err("模拟提交前中断".into()) };
                let r = matchsync::ingest(&h.conn, "demo", &seq.to_string(), &[rec], if fault { Some(&hook) } else { None });
                assert_eq!(r.is_err(), fault, "step {i}");
            }
            "replay" => {
                let seq = s["seq"].as_i64().unwrap();
                let data = h.sent[&seq].clone();
                let rec = rec_of(&h, &data);
                matchsync::ingest(&h.conn, "demo", &seq.to_string(), &[rec], None).unwrap();
            }
            "manual" => {
                let id = clip_id(&h, s["clip"].as_str().unwrap());
                annotate::set(
                    &h.conn,
                    &id,
                    &annotate::AnnotationChange {
                        favorite: s["is_favorite"].as_bool(),
                        kills_override: Some(s["kills_override"].as_i64()),
                        ..Default::default()
                    },
                )
                .unwrap();
            }
            "restart" => {
                let p = h.path.clone();
                h.conn = Connection::open_in_memory().unwrap(); // 释放旧连接
                h.conn = db::open(&p).unwrap();
            }
            "rename_account" => {
                matchsync::rename_account(&h.conn, s["account_id"].as_str().unwrap(), s["alias"].as_str().unwrap()).unwrap();
            }
            o => panic!("未知操作 {o}"),
        }
        if let Some(e) = s.get("expect") {
            let e = e.as_array().unwrap();
            let (cursor, clips, attached, pending, groups, unlinked) = snapshot(&h);
            let want_groups: BTreeMap<String, Vec<String>> = serde_json::from_value(e[5].clone()).unwrap();
            let got = (cursor, clips, attached, pending, groups.clone(), unlinked);
            let want = (
                e[1].as_i64().unwrap(),
                e[2].as_i64().unwrap(),
                e[3].as_i64().unwrap(),
                e[4].as_i64().unwrap(),
                want_groups,
                e[6].as_i64().unwrap(),
            );
            assert_eq!(got, want, "检查点 {} (step {i})", e[0]);
            println!("检查点 {} 通过：{:?}", e[0], got);
            checked += 1;
        }
    }
    assert_eq!(checked, 7);
    // final
    let fin = &ev["final"];
    let a = clip_id(&h, "a");
    let (acc, rid, rev, t, won, kauto): (String, String, i64, Option<i64>, Option<i64>, Option<i64>) = h
        .conn
        .query_row(
            "SELECT m.account_id, cm.record_id, r.revision, cl.time_ms, m.won, cm.kills_auto FROM clip_matches cm JOIN matches m ON m.id=cm.match_id
             JOIN records r ON r.record_id=cm.record_id AND r.source=cm.source JOIN clips cl ON cl.id=cm.clip_id WHERE cm.clip_id=?1",
            params![a],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    let fa = &fin["a"];
    assert_eq!(acc, fa["account_id"].as_str().unwrap());
    assert_eq!(rid, fa["record_id"].as_str().unwrap());
    assert_eq!(rev, fa["revision"].as_i64().unwrap());
    assert_eq!(t, fa["time_ms"].as_i64());
    assert_eq!(won, Some(1));
    assert_eq!(kauto, fa["automatic_kills"].as_i64());
    let ann = annotate::get(&h.conn, &a).unwrap();
    assert_eq!(ann.kills_override, Some(0));
    assert!(ann.favorite);
    assert_eq!(annotate::display_kills(&h.conn, &a).unwrap(), fa["display_kills"].as_i64().unwrap());
    let c = clip_id(&h, "c");
    let (acc_c, won_c): (String, Option<i64>) = h
        .conn
        .query_row(
            "SELECT m.account_id, m.won FROM clip_matches cm JOIN matches m ON m.id=cm.match_id WHERE cm.clip_id=?1",
            params![c],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(acc_c, "u2");
    assert_eq!(won_c, Some(0), "负与未知区分");
    let mut st = h.conn.prepare("SELECT record_id FROM records WHERE status='pending' ORDER BY record_id").unwrap();
    let pend: Vec<String> = st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    assert_eq!(pend, vec!["r4", "r5"]);
    // 同名账号（演示/演示）不串局；改名后 ID 不变
    let alias: String = h.conn.query_row("SELECT alias FROM accounts WHERE id='u2'", [], |r| r.get(0)).unwrap();
    assert_eq!(alias, "改名后");
    // 清除人工覆盖后恢复自动值
    annotate::set(&h.conn, &a, &annotate::AnnotationChange { kills_override: Some(None), ..Default::default() }).unwrap();
    assert_eq!(annotate::display_kills(&h.conn, &a).unwrap(), 5);
    drop(st);
    let _ = std::fs::remove_dir_all(&dir);
}
