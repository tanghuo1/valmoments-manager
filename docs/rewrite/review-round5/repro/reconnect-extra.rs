    // 在 crates/library/src/reconnect.rs 的 mod tests 末尾插入。仅使用 setup 创建的临时文件与 SQLite。
    #[test]
    fn review5_reconnect_register_failure_must_roll_back() {
        let (d, c) = setup("review5-rollback");
        let f = d.join("lib").join("a.mp4");
        let path = f.to_string_lossy();
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        let old = resolve_target(&c, &path, false).unwrap().clip_id;
        let snapshot = || -> (String, String, Option<String>, i64) {
            c.query_row(
                "SELECT path_key, status, superseded_by, (SELECT COUNT(*) FROM clips) FROM clips WHERE id=?1",
                params![&old],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            ).unwrap()
        };
        let before = snapshot();
        std::fs::rename(&f, d.join("original.mp4")).unwrap();
        std::fs::write(&f, bytes(9, 300_000)).unwrap();
        assert!(matches!(resolve_target(&c, &path, false), Err(TargetError::Stale { .. })));
        assert_eq!(snapshot(), before, "未确认不得改库");
        c.execute_batch(
            "CREATE TEMP TRIGGER review5_interrupt BEFORE INSERT ON clips
             BEGIN SELECT RAISE(ABORT, 'review5_insert_failure'); END;"
        ).unwrap();
        let result = resolve_target(&c, &path, true);
        assert!(matches!(&result, Err(TargetError::Db(e)) if e.contains("review5_insert_failure")),
                "未命中预定的登记失败点，实际 {result:?}");
        let after = snapshot();
        assert_eq!(after, before, "新记录插入失败后原记录必须不变。字段依次为 path_key/status/superseded_by/总行数，实际返回 {result:?}");
    }

    #[test]
    fn review5_reconnect_confirmation_must_not_authorize_another_file() {
        let (d, c) = setup("review5-reconfirm");
        let f = d.join("lib").join("a.mp4");
        let path = f.to_string_lossy();
        std::fs::write(&f, bytes(1, 300_000)).unwrap();
        let old = resolve_target(&c, &path, false).unwrap().clip_id;
        std::fs::rename(&f, d.join("original.mp4")).unwrap();
        std::fs::write(&f, bytes(9, 300_000)).unwrap();
        let shown_b = identity::capture(&f).unwrap();
        assert!(matches!(resolve_target(&c, &path, false), Err(TargetError::Stale { clip_id, .. }) if clip_id == old));
        // 弹窗显示的是 B，确认前 C 占据同一路径。当前前端只传布尔确认位。
        std::fs::rename(&f, d.join("shown-b.mp4")).unwrap();
        std::fs::write(&f, bytes(33, 300_000)).unwrap();
        assert!(identity::check(&shown_b, &f).is_err());
        let result = resolve_target(&c, &path, true);
        let registered_c = result.as_ref().ok().and_then(|t| t.ident.as_ref()).is_some_and(|v| identity::check(v, &f).is_ok());
        let state: (String, Option<String>, i64) = c.query_row(
            "SELECT status, superseded_by, (SELECT COUNT(*) FROM clips) FROM clips WHERE id=?1",
            params![&old], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).unwrap();
        assert!(matches!(&result, Err(TargetError::Stale { .. })) && state.1.is_none() && state.2 == 1,
                "B 的确认不能授权 C，实际 C 已登记={registered_c}，原记录(status, superseded_by, 总行数)={state:?}，返回={result:?}");
    }
