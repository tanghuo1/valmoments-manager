    #[test]
    fn review6_non_sampled_edit_during_confirmation() {
        use std::io::{Write,Seek,SeekFrom};
        let (d,c)=setup("review6-nonsampled");
        let f=d.join("lib").join("a.mp4");
        let path=f.to_string_lossy();
        std::fs::write(&f,bytes(1,300_000)).unwrap();
        resolve_target(&c,&path,None).unwrap();
        std::fs::rename(&f,d.join("original.mp4")).unwrap();
        std::fs::write(&f,bytes(9,300_000)).unwrap();
        let t=std::fs::metadata(&f).unwrap().modified().unwrap();
        let before=std::fs::read(&f).unwrap();
        let cf=stale_cf(&c,&path);
        let mut fh=std::fs::OpenOptions::new().write(true).open(&f).unwrap();
        fh.seek(SeekFrom::Start(215000)).unwrap();
        fh.write_all(&[before[215000]^1;512]).unwrap();
        fh.sync_all().unwrap();
        fh.set_modified(t).unwrap();
        drop(fh);
        assert_ne!(std::fs::read(&f).unwrap(),before);
        let same=identity::capture(&f).as_ref()==Some(&cf.candidate);
        let r=resolve_target(&c,&path,Some(&cf));
        let rows:i64=c.query_row("SELECT COUNT(*) FROM clips",[],|r|r.get(0)).unwrap();
        eprintln!("原身份判为相同={same}, 确认被接收={}, 当前行数={rows}",r.is_ok());
        assert!(r.is_err() && rows==1, "确认期间修改了采样外的内容，不能按之前的确认登记");
    }
