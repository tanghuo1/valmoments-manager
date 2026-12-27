//! 第一轮审核 R5/R6 的复现测试（修复后同一组断言必须通过；基线版本见 docs/rewrite/evidence/round2/before/），放进基线源码的
//! desktop/crates/library/tests/ 下运行，用来证明修复前问题确实存在。修复后的回归测试在各模块的 tests 里。
use rusqlite::params;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use vm_library::{annotate, fileops, legacy, scan};

fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vm-repro-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn agent_of(c: &rusqlite::Connection, file: &str) -> Option<String> {
    c.query_row(
        "SELECT m.agent FROM clips cl JOIN clip_matches cm ON cm.clip_id=cl.id JOIN matches m ON m.id=cm.match_id WHERE cl.file_name=?1",
        params![file],
        |r| r.get(0),
    )
    .ok()
}

/// R5：第一行缺 path、第二行有效 → 第二行的对局字段被第一行顶替
#[test]
fn r5_missing_path_row_shifts_fields() {
    let d = tmp("r5shift");
    std::fs::create_dir_all(d.join("media")).unwrap();
    std::fs::write(d.join("media/b.mp4"), "b").unwrap();
    let mp = d.join("m.json");
    std::fs::write(
        &mp,
        serde_json::json!({"version": 1, "account_id": "acc", "clips": [
        {"record_id": "r-a", "agent": "错位芮娜", "match_id": "m-a"},
        {"record_id": "r-b", "path": "media/b.mp4", "agent": "捷风", "match_id": "m-b"}]})
        .to_string(),
    )
    .unwrap();
    let c = vm_library::db::open(&d.join("db.sqlite")).unwrap();
    let (_, pv) = legacy::preview_manifest(&c, &mp).unwrap();
    legacy::commit_manifest(&c, &mp, &pv).unwrap();
    assert_eq!(agent_of(&c, "b.mp4").as_deref(), Some("捷风"), "b.mp4 的英雄被第一行（缺路径）的字段顶替");
}

/// R5：缺账号导入后补齐账号重导，仍然关联不上（revision 固定为 1 被跳过）
#[test]
fn r5_account_backfill_ignored() {
    let d = tmp("r5acct");
    std::fs::create_dir_all(d.join("media")).unwrap();
    std::fs::write(d.join("media/a.mp4"), "a").unwrap();
    let mp = d.join("m.json");
    let clips = serde_json::json!([{"record_id": "r-a", "path": "media/a.mp4", "agent": "芮娜", "match_id": "M-1"}]);
    std::fs::write(&mp, serde_json::json!({"version": 1, "clips": clips}).to_string()).unwrap();
    let c = vm_library::db::open(&d.join("db.sqlite")).unwrap();
    let (_, pv) = legacy::preview_manifest(&c, &mp).unwrap();
    legacy::commit_manifest(&c, &mp, &pv).unwrap();
    std::fs::write(&mp, serde_json::json!({"version": 1, "account_id": "acc-9", "clips": clips}).to_string()).unwrap();
    let (_, pv) = legacy::preview_manifest(&c, &mp).unwrap();
    legacy::commit_manifest(&c, &mp, &pv).unwrap();
    let n: i64 = c.query_row("SELECT count(*) FROM clip_matches", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1, "补齐账号重导后应关联 1 段");
}

fn write_big(p: &Path, seed: u8, len: usize, age_s: u64) {
    let data: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
    std::fs::write(p, data).unwrap();
    let t = std::time::SystemTime::now() - std::time::Duration::from_secs(age_s);
    std::fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
}

/// R6：同路径原地覆盖成另一段内容 → 新内容沿用旧 ID 并继承收藏和手动几杀
#[test]
fn r6_replaced_file_inherits_favorite() {
    let d = tmp("r6scan");
    let root = d.join("录像");
    std::fs::create_dir_all(&root).unwrap();
    write_big(&root.join("a.mp4"), 1, 300_000, 60);
    let c = vm_library::db::open(&d.join("db.sqlite")).unwrap();
    let sid = scan::add_source(&c, &root.to_string_lossy(), "clip_dir", "manual").unwrap();
    scan::scan_source(&c, &sid, &AtomicBool::new(false)).unwrap();
    let id: String = c.query_row("SELECT id FROM clips", [], |r| r.get(0)).unwrap();
    annotate::set(&c, &id, &annotate::AnnotationChange { favorite: Some(true), ..Default::default() }).unwrap();
    {
        use std::io::Write;
        let data: Vec<u8> = (0..310_000usize).map(|i| (i as u8).wrapping_mul(17).wrapping_add(99)).collect();
        let mut f = std::fs::File::options().write(true).truncate(true).open(root.join("a.mp4")).unwrap();
        f.write_all(&data).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(30)).unwrap();
    }
    scan::scan_source(&c, &sid, &AtomicBool::new(false)).unwrap();
    let now: String = c.query_row("SELECT id FROM clips WHERE file_name='a.mp4' AND status != 'offline'", [], |r| r.get(0)).unwrap();
    let fav = annotate::get(&c, &now).unwrap().favorite;
    assert!(now != id && !fav, "替换进来的新文件沿用旧 ID {id} 并继承收藏={fav}");
}

/// R6：确认期间同路径换成同大小、修改时间相同的另一段内容 → 计划仍会执行到新文件
#[test]
fn r6_plan_executes_on_swapped_file() {
    let d = tmp("r6ops");
    let root = d.join("源");
    std::fs::create_dir_all(&root).unwrap();
    write_big(&root.join("x.mp4"), 1, 200_000, 60);
    let c = vm_library::db::open(&d.join("db.sqlite")).unwrap();
    let sid = scan::add_source(&c, &root.to_string_lossy(), "clip_dir", "manual").unwrap();
    scan::scan_source(&c, &sid, &AtomicBool::new(false)).unwrap();
    let x: String = c.query_row("SELECT id FROM clips", [], |r| r.get(0)).unwrap();
    let p = fileops::plan(&c, &[x], fileops::Action::Move, Some(&d.join("目标")), &[]).unwrap();
    {
        use std::io::Write;
        let data: Vec<u8> = (0..200_000usize).map(|i| (i as u8).wrapping_mul(7).wrapping_add(200)).collect();
        let mut f = std::fs::File::options().write(true).open(root.join("x.mp4")).unwrap();
        f.write_all(&data).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(p.items[0].mtime_ms as u64)).unwrap();
    }
    let r = fileops::apply(&c, &p, &[], &fileops::recycle);
    assert!(!r[0].ok && root.join("x.mp4").exists(), "确认后被替换的文件仍被移动：{}", r[0].message);
}
