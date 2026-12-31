    #[test]
    #[ignore = "Set VM_REVIEW_VOLUME to a writable temporary directory on a different drive"]
    fn review6_cross_volume_db_rollback() {
        let env = Env::new("review6-volume");
        let dir = std::path::PathBuf::from(std::env::var_os("VM_REVIEW_VOLUME").unwrap())
            .join(format!("review6-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let (store, db) = (DraftStore::new(dir.clone()), env.conn());
        let path = env.a_path();
        assert_ne!(dir.components().next(), path.components().next(), "two volumes needed");
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        let mut s = Slot::new(EditSession::new(p),None,true);
        save(&store,&db,&mut s,&path,1).unwrap();
        let before=std::fs::read(&path).unwrap();
        edit(&mut s,&store,Edit::Remove{segment_id:"seg-3".into()});
        db.execute_batch("CREATE TEMP TRIGGER stop_review BEFORE INSERT ON projects BEGIN SELECT RAISE(ABORT,'review6-db-fault'); END;").unwrap();
        let result=save_detailed(&store,&db,&mut s,&path,2);
        let intact=std::fs::read(&path).unwrap()==before;
        let auto=store.read_session(&s.session.project().id).is_some();
        let backed=std::fs::read_dir(dir.join("replaced")).into_iter().flatten().flatten().any(|b|std::fs::read(b.path()).ok().as_ref()==Some(&before));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(result.is_err() && intact && auto,"跨卷恢复结果={result:?}, 目标原字节保留={intact}, 备份存在={backed}, 草稿存在={auto}");
    }
