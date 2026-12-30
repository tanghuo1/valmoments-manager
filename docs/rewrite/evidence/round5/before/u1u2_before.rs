//! 修前复现：按 d0b977a8 src-tauri/commands.rs 的 open_project / reopen_pending / resolve_recovery / save_project_inner
//! 逐行搬来的同等逻辑（槽位用本地结构），用真实临时目录与 SQLite。断言写的是正确行为，修前预期失败。
use rusqlite::params;
use vm_core::edit::Edit;
use vm_core::{EditSession, ProjectV1};
use vm_library::drafts::{DraftProbe, DraftStore};

const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");

struct Slot { session: EditSession, dirty: bool, read_only: bool, recovery_key: Option<String> }

fn env(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vmu-before-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
// commands.rs open_project（d0b977a8）：内容不同则归档，失败只读
fn open_project(store: &DraftStore, p: ProjectV1) -> Slot {
    let id = p.id.clone();
    let mut s = Slot { session: EditSession::new(p), dirty: false, read_only: false, recovery_key: None };
    let needs = match store.probe_session(&id) { DraftProbe::None => false, DraftProbe::Readable { project, .. } => &project != s.session.project(), _ => true };
    if needs {
        match store.archive_session(&id, "autosave") { Ok(Some(pd)) => s.recovery_key = Some(pd.key), Ok(None) => {}, Err(_) => s.read_only = true }
    }
    s
}
fn edit(store: &DraftStore, s: &mut Slot, e: Edit) {
    let r = s.session.revision();
    s.session.apply(r, &e).unwrap();
    s.dirty = true;
    if !s.read_only { store.write_session(s.session.project()).unwrap(); }
}

#[test]
fn u1_before_reopen_pending_overwrites_c() {
    let d = env("u1");
    let conn = vm_library::db::open(&d.join("library.db")).unwrap();
    let a = ProjectV1::from_json(SAMPLE).unwrap();
    let af = d.join("A.vmproj");
    std::fs::write(&af, a.to_json_pretty()).unwrap();
    conn.execute("INSERT INTO projects(id,path,name,updated_ms) VALUES(?1,?2,?3,1)", params![a.id, af.to_string_lossy(), a.name]).unwrap();
    let store = DraftStore::new(d.join(".autosave"));
    { let mut s = open_project(&store, a.clone()); edit(&store, &mut s, Edit::Remove { segment_id: "seg-2".into() }); }
    let (c, kb) = {
        let mut s = open_project(&store, a.clone());
        let kb = s.recovery_key.clone().unwrap();
        s.recovery_key = None; // later
        edit(&store, &mut s, Edit::Remove { segment_id: "seg-3".into() });
        (s.session.project().clone(), kb)
    };
    // 重启：commands.rs reopen_pending（工程未打开）→ 以 A 新建干净槽，不检查磁盘会话草稿
    let store = DraftStore::new(d.join(".autosave"));
    let s = Slot { session: EditSession::new(a.clone()), dirty: false, read_only: false, recovery_key: Some(kb.clone()) };
    // resolve_recovery(restore)：protect = dirty || can_undo = false
    let protect = s.dirty || s.session.can_undo();
    store.restore_pending(&s.session, s.session.revision(), protect, &kb).unwrap();
    let kept = store.list_pending().iter().any(|p| store.load_pending(&p.key).ok().as_ref() == Some(&c))
        || store.read_session(&a.id).map(|x| x.0) == Some(c.clone());
    assert!(kept, "C 应仍可恢复（修前：C 被 B 覆盖，恢复列表里也没有）");
}

#[test]
fn u2_before_save_clears_read_only() {
    let d = env("u2");
    let a = ProjectV1::from_json(SAMPLE).unwrap();
    let af = d.join("A.vmproj");
    std::fs::write(&af, a.to_json_pretty()).unwrap();
    let mut store = DraftStore::new(d.join(".autosave"));
    let mut c = a.clone();
    c.timeline.truncate(1);
    store.write_session(&c).unwrap();
    store.fail_archive = true;
    let mut s = open_project(&store, a.clone());
    assert!(s.read_only);
    let before = std::fs::read(&af).unwrap();
    // commands.rs save_project_inner（d0b977a8）：不看只读，直接原子写入并清除只读
    let refused = false;
    if !refused {
        std::fs::write(&af, s.session.project().to_json_pretty().replace("  ", " ")).unwrap();
        s.read_only = false;
    }
    assert!(s.read_only && std::fs::read(&af).unwrap() == before, "只读工程不应被原位保存（修前：保存成功且只读被清除）");
}

#[test]
fn u3_before_legacy_project_takes_current_file_as_original() {
    // d0b977a8 commands.rs export_guards：引用身份 → 库记录 → 此刻磁盘（capture）
    let d = env("u3");
    let conn = vm_library::db::open(&d.join("library.db")).unwrap();
    let f = d.join("old.mp4");
    std::fs::write(&f, (0..300_000u32).map(|i| (i as u8).wrapping_mul(31).wrapping_add(0xB0)).collect::<Vec<u8>>()).unwrap(); // 此刻是 B
    let mut p = ProjectV1::from_json(SAMPLE).unwrap();
    for m in p.media.iter_mut() { m.path = f.to_string_lossy().to_string(); m.clip_id = Some("clip-from-old-library".into()); m.ident = None; }
    let guards: Vec<vm_library::identity::Guard> = p.media.iter().filter_map(|m| {
        let ident = m.ident.clone().or_else(|| m.clip_id.as_deref().and_then(|cid| vm_library::identity::from_db(&conn, cid))).or_else(|| vm_library::identity::capture(std::path::Path::new(&m.path)))?;
        Some(vm_library::identity::Guard { media_id: m.id.clone(), path: m.path.clone(), ident })
    }).collect();
    let planned = vm_library::identity::check_all(&guards).is_ok() && !guards.is_empty();
    assert!(!planned, "没有可信来源的旧工程不应生成导出计划（修前：把此刻的 B 当作原件，核对通过）");
}
