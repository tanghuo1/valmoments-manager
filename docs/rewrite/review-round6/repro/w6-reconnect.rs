    // Drop inside src-tauri/src/commands.rs::tests. Temp-file SQLite, synthetic bytes, deterministic probe.
    fn review6_rc(kind: &str) {
        let d = tmp(&format!("review6-{kind}"));
        let st = state(&d);
        let f = d.join("lib").join("a.mp4");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let put = |n| std::fs::write(&f, body(n)).unwrap();
        let fp = f.to_string_lossy().to_string();
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.media.iter_mut().for_each(|m| m.clip_id = None);
        let mut pr = probe_for(p.media("a").unwrap(), 300_000);
        if kind == "force" { pr.video.width += 16; }
        let probe = |_: &Path| Ok(pr.clone());
        let pid = p.id.clone();
        st.projects.lock().unwrap().insert(pid.clone(), ProjectSlot::new(EditSession::new(p), None, true));
        let rev = || st.projects.lock().unwrap().get(&pid).unwrap().session.revision();
        let r0 = rev();
        let call = |force, token| reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), force, token, &probe);
        let mut token = None;
        if kind == "refresh" {
            put(1);
            vm_library::reconnect::resolve_target(&st.db.lock().unwrap(), &fp, None).unwrap();
            std::fs::remove_file(&f).unwrap();
            put(2);
            let e = call(false, None).unwrap_err();
            assert_eq!(e.code, "RECONNECT_STALE");
            token = Some(e.details["confirm_token"].as_str().unwrap().to_owned());
            // While B is pending, an independent action has already indexed C.
            std::fs::remove_file(&f).unwrap();
            put(3);
            let c = st.db.lock().unwrap();
            let cf = match vm_library::reconnect::resolve_target(&c, &fp, None) {
                Err(vm_library::reconnect::TargetError::Stale { confirm, .. }) => confirm,
                _ => panic!("C must differ from A")
            };
            vm_library::reconnect::resolve_target(&c, &fp, Some(&cf)).unwrap();
        } else {
            put(2);
            if kind == "force" {
                let e = call(false, None).unwrap_err();
                assert_eq!(e.code, "RECONNECT_MISMATCH");
                std::fs::remove_file(&f).unwrap();
                put(3);
            }
            if kind == "release" {
                let c = st.db.lock().unwrap();
                assert!(c.is_autocommit());
                c.execute_batch("PRAGMA foreign_keys = ON;
                    CREATE TABLE review6_parent(id INTEGER PRIMARY KEY);
                    CREATE TABLE review6_child(pid INTEGER REFERENCES review6_parent(id) DEFERRABLE INITIALLY DEFERRED);
                    CREATE TRIGGER review6_late AFTER INSERT ON clips BEGIN
                    INSERT INTO review6_child(pid) VALUES(1); END;").unwrap();
            }
        }
        let before = clips_dump(&st);
        let out = call(kind == "force", token);
        let committed = st.db.lock().unwrap().is_autocommit();
        let after = clips_dump(&st);
        let r1 = rev();
        let error = out.as_ref().err().map(|e| (e.code.clone(), e.message.clone()));
        if kind == "control" {
            assert!(out.is_ok() && r1 > r0 && committed && after.len() == 1);
        } else {
            assert!(out.is_err() && committed && r0 == r1 && before == after,
                "{kind} error={error:?}, autocommit={committed}, revision={r0}->{r1}, clips={}->{}, unchanged={}",
                before.len(), after.len(), before == after);
        }
    }
    #[test]
    fn review6_rc_good_control() { review6_rc("control"); }
    #[test]
    fn review6_rc_release_failure() { review6_rc("release"); }
    #[test]
    fn review6_rc_indexed_during_prompt() { review6_rc("refresh"); }
    #[test]
    fn review6_rc_mismatch_swapped() { review6_rc("force"); }
