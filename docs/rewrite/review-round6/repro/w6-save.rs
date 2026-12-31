    // Insert within workspace.rs::tests. Real temporary project, draft and SQLite.
    fn review6_restore_via_archive(restart: bool, external: bool) {
        let env = Env::new(&format!("r6pending-{restart}-{external}"));
        let path = env.a_path();
        let (mut a, c) = crash_with_c(&env);
        let (store, db) = (env.store(), env.conn());
        if external {
            a.name = Some("同 ID，磁盘另有用户修改".into());
            crate::drafts::write_atomic(&path, a.to_json_pretty().as_bytes()).unwrap();
            assert!(open_session_draft(&store, &db, &a.id).unwrap().conflict.is_some(),
                    "直接找回草稿是对照，应该检测出同 ID 外改");
        }
        let original = std::fs::read(&path).unwrap();
        let mut slot = open_file(&store, &path).unwrap();
        if restart {
            let key = slot.recovery.as_ref().unwrap().key.clone();
            resolve_recovery(&store, &mut slot, "later", None).unwrap();
            drop(slot);
            slot = reopen_pending(&env.store(), &env.conn(), &key).unwrap();
        }
        let rv = slot.session.revision();
        resolve_recovery(&store, &mut slot, "restore", Some(rv)).unwrap();
        assert_eq!(slot.session.project(), &c);
        let r = save_detailed(&store, &db, &mut slot, &path, 987);
        let intact = std::fs::read(&path).unwrap() == original;
        if external {
            assert!(r.is_err() && intact && draft_kept(&store, &a.id, &c),
                "同 ID 外改后恢复不得默认覆盖，reopen_pending={restart}, save={r:?}, 原文件保留={intact}, 独立草稿保留={}, 冲突={:?}",
                draft_kept(&store, &a.id, &c), slot.conflict);
        } else {
            assert!(r.is_ok() && read_project(&path).unwrap() == c, "原文件未变的对照应可保存: {r:?}");
        }
    }

    #[test]
    fn review6_archive_control() { review6_restore_via_archive(false, false); }
    #[test]
    fn review6_open_restore_changed_base() { review6_restore_via_archive(false, true); }
    #[test]
    fn review6_pending_restore_changed_base() { review6_restore_via_archive(true, true); }

    #[test]
    fn review6_backup_pruning_isolated_by_project() {
        let env = Env::new("r6backup");
        let (store, db) = (env.store(), env.conn());
        let backups = store.root.join("replaced");
        let mut other_before = Vec::new();
        for (id, count) in [("sample-0", 1), ("sample", 5)] {
            let mut p = ProjectV1::from_json(SAMPLE).unwrap();
            p.id = id.to_string();
            let path = env.d.join(format!("{id}.vmproj"));
            let mut s = Slot::new(EditSession::new(p), None, true);
            save(&store, &db, &mut s, &path, 1_800_000_000_000).unwrap();
            if id == "sample-0" { other_before = std::fs::read(&path).unwrap(); }
            for i in 1..=count {
                if i == 1 { edit(&mut s, &store, Edit::Remove { segment_id: "seg-3".into() }); }
                save(&store, &db, &mut s, &path, 1_800_000_000_000+i).unwrap();
            }
            let retained = std::fs::read_dir(&backups).unwrap().flatten()
                .any(|f| std::fs::read(f.path()).unwrap() == other_before);
            assert!(retained, "保存 {id} 后不应清除 sample-0 仅有的一份旧版本");
        }
    }
