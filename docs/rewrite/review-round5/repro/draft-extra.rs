    // Insert inside crates/library/src/workspace.rs::tests, before its closing brace.
    // Real temp project + DB + autosave. No UI or production project is accessed.
    fn review5_saved_path_case(replace_file: bool) {
        let env = Env::new(if replace_file { "r5-other-id" } else { "r5-control" });
        let path = env.a_path();
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let c = {
            let (store, db) = (env.store(), env.conn());
            let mut slot = Slot::new(EditSession::new(a.clone()), None, true);
            save(&store, &db, &mut slot, &path, 1).unwrap();
            edit(&mut slot, &store, Edit::Remove { segment_id: "seg-3".into() });
            slot.session.project().clone()
        }; // crash: C exists on disk, DB still points to A's path
        if replace_file {
            let mut b = a.clone();
            b.id = "review5-independent-b".into();
            b.name = Some("独立工程 B".into());
            crate::drafts::write_atomic(&path, b.to_json_pretty().as_bytes()).unwrap();
            assert_eq!(read_project(&path).unwrap(), b);
        }
        // An older file copied with timestamps preserved: C is listed on startup.
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        let (store, db) = (env.store(), env.conn());
        assert!(mtime_ms(&store.session_path(&a.id)) > mtime_ms(&path));
        let before = std::fs::read(&path).unwrap();
        let before_id = read_project(&path).unwrap().id;
        let outcome = match open_session_draft(&store, &db, &a.id) {
            Ok(mut slot) => {
                assert_eq!(slot.session.project(), &c);
                match slot.path.clone() {
                    Some(target) if target == path => save(&store, &db, &mut slot, &target, 2),
                    _ => Err("恢复未绑定到原路径".to_string()),
                }
            }
            Err(e) => Err(format!("恢复被拒绝: {e:?}")),
        };
        let after = read_project(&path).unwrap();
        if !replace_file {
            outcome.expect("同 ID 对照应允许保存");
            assert_eq!(after, c);
            return;
        }
        let intact = std::fs::read(&path).unwrap() == before;
        let kept = store.read_session(&a.id).is_some_and(|(p, _)| p == c)
            || !pending_with(&store, &c).is_empty();
        assert!(intact && kept,
            "恢复 A 的 C 草稿不可静默覆盖不同 ID 的 B，且 C 必须可找回。保存结果={outcome:?}, 原目标ID={before_id}, 实际ID={}, 目标原字节保留={intact}, 草稿可找回={kept}",
            after.id);
    }

    #[test]
    fn review5_same_id_restored_draft_can_save() {
        review5_saved_path_case(false);
    }

    #[test]
    fn review5_different_id_at_saved_path_must_not_be_overwritten() {
        review5_saved_path_case(true);
    }
