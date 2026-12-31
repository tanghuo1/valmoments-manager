    #[cfg(windows)]
    #[test]
    fn review6_rollback_locked_target_reports_truth() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::{Instant,Duration};
        let env = Env::new("review6-real-rollback");
        let (store, db) = (env.store(),env.conn());
        let path=env.a_path();
        let p=ProjectV1::from_json(SAMPLE).unwrap();
        let mut s=Slot::new(EditSession::new(p.clone()),None,true);
        save(&store,&db,&mut s,&path,1).unwrap();
        let before=std::fs::read(&path).unwrap();
        edit(&mut s,&store,Edit::Remove{segment_id:"seg-3".into()});
        let other=env.conn();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        db.busy_timeout(Duration::from_millis(1800)).unwrap();
        let file=path.clone();
        let orig=before.clone();
        let guard=std::thread::spawn(move || {
            let until=Instant::now()+Duration::from_secs(5);
            while Instant::now()<until {
                if std::fs::read(&file).is_ok_and(|b|b!=orig) {
                    if let Ok(h)=std::fs::OpenOptions::new().read(true).share_mode(3).open(&file){return Some(h)}
                }
                std::thread::sleep(Duration::from_millis(3));
            }
            None
        });
        let r=save_detailed(&store,&db,&mut s,&path,2);
        let lock=guard.join().unwrap();
        other.execute_batch("ROLLBACK").unwrap();
        let intact=std::fs::read(&path).unwrap()==before;
        let backed=std::fs::read_dir(store.root.join("replaced")).into_iter().flatten().flatten().any(|b|std::fs::read(b.path()).ok().as_ref()==Some(&before));
        let auto=store.read_session(&p.id).is_some();
        eprintln!("锁定目标={}, 返回={r:?}, 目标原字节保留={intact}, 备份存在={backed}, 草稿存在={auto}",lock.is_some());
        assert!(r.is_err() && auto, "数据库忙时不可成功或丢失草稿");
        assert!(intact || (backed && !format!("{r:?}").contains("已恢复原状")), "回滚被阻止时必须报告真实状态，提供可恢复备份");
        drop(lock);
    }
