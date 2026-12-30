#[test]
fn review5_replace_undo_redo_save_reopen() {
    let env = Env::new("r5-replace-roundtrip");
    let path = env.a_path();
    let a = ProjectV1::from_json(SAMPLE).unwrap();
    let mut new_source = a.media[0].clone();
    new_source.id = "r5-replacement".to_string();
    new_source.path = "alternate-source.mp4".to_string();
    let batch = Edit::Batch { edits: vec![
       Edit::AddMedia { media: new_source.clone() },
       Edit::Replace { segment_id:a.timeline[0].id.clone(), media_id:new_source.id.clone(),
                       in_pts:new_source.start_pts, out_pts:new_source.end_pts() }
    ] };
    let expected = {
      let store=env.store(); let db=env.conn();
      let mut s=Slot::new(EditSession::new(a.clone()),None,true);
      save(&store,&db,&mut s,&path,1).unwrap();
      edit(&mut s,&store,batch.clone());
      let replaced=s.session.project().clone();
      assert_eq!(replaced.timeline.len(),a.timeline.len());
      assert_eq!(replaced.timeline[0].media_id,new_source.id);
      s.session.undo(s.session.revision()).unwrap();
      autosave(&store,&mut s).unwrap();
      assert_eq!(s.session.project(),&a);
      s.session.redo(s.session.revision()).unwrap();
      autosave(&store,&mut s).unwrap();
      assert_eq!(s.session.project(),&replaced);
      save(&store,&db,&mut s,&path,2).unwrap();
      replaced
    };
    let restored=open_file(&env.store(),&path).unwrap();
    assert_eq!(restored.session.project(),&expected);
    let mut locked=a.clone();locked.timeline[0].locked=true;
    let mut s=EditSession::new(locked.clone());
    assert!(s.apply(s.revision(), &batch).is_err());
    assert_eq!(s.project(),&locked);
}
