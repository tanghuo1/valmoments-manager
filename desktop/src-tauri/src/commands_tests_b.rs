//! 第七轮 B：工作台贯通矩阵（命令层，走与界面相同的函数）。
//! 同一组测试工程：A（已保存，第 1 段锁定）、同 ID 外改版 A′、异 ID 版 B、先后两份草稿 D1（基于 A）与 D2（基于保存后的 D1），
//! 贯通 打开 → 崩溃重启 → 直接恢复 → 保存 → 再崩溃 → 外部改盘 → 打开（来源冲突）→ 稍后处理 → 重启后从待恢复列表重开
//! → 查看草稿（只能另存）→ 另存 → 异 ID 文件 → 归档失败只读 → 重试归档。
//! 每一步记录：工程、来源、revision、片段顺序、锁定、提示、按界面规则应可点的按钮。
//! 记录（规范化后）就是前端 e2e 的输入：ui/e2e/fixtures/b-matrix.json。e2e 把每一步的视图交给真实前端构建渲染，核对实际按钮与这里的期望一致。
//! 本测试把重新生成的记录与已提交的夹具逐项比对（投影：步骤、revision、片段、锁定、提示种类、期望按钮）；
//! 设 VM_B_FIXTURE_OUT=<路径> 时改为写出新夹具（更新流程，见 batch3-notes.md）。

use super::tests::{cmd_edit_autosave, cmd_view, state, tmp, SAMPLE};
use super::tests_c::{gen_src, pick, scan_dir, tools};
use super::*;

/// 按 Workbench.svelte 的显示规则，从视图推出应可点的按钮与提示条按钮（e2e 用真实前端核对这条规则）
fn expect_ui(v: &ProjectView) -> Value {
    let ro = v.read_only;
    let no_source =
        v.project.media.iter().any(|m| m.clip_id.is_none() && m.ident.is_none() && v.project.timeline.iter().any(|s| s.media_id == m.id));
    let mut banners: Vec<Vec<&str>> = Vec::new();
    if ro {
        banners.push(vec!["重试归档", "另存为新工程"]);
    }
    if v.conflict.is_some() && !ro {
        banners.push(vec!["另存为新工程"]);
    }
    if v.save_issue.is_some() {
        banners.push(vec!["重试保存", "另存为新工程"]);
    }
    if let (Some(r), false) = (&v.recovery, ro) {
        banners.push(if r.error.is_some() {
            vec!["知道了"]
        } else if r.source_conflict.is_some() {
            vec!["保留当前版", "查看草稿", "另存副本"]
        } else {
            vec!["恢复草稿", "保留原版", "稍后处理"]
        });
    }
    // 来源未核对：后端 unverified 与「时间线用到却无可信来源」的素材合并去重（同 Workbench.svelte 的 unverified），
    // 每份在工程素材表里的素材一行「确认来源 / 重新选择…」，整块排在恢复提示之后（只读时按钮仍在、只是不可点）
    let mut unverified: Vec<&str> = v.unverified.iter().map(String::as_str).collect();
    for m in &v.project.media {
        if m.clip_id.is_none()
            && m.ident.is_none()
            && v.project.timeline.iter().any(|s| s.media_id == m.id)
            && !unverified.contains(&m.id.as_str())
        {
            unverified.push(m.id.as_str());
        }
    }
    let unverified_rows = unverified.iter().filter(|id| v.project.media.iter().any(|m| m.id == **id)).count();
    if unverified_rows > 0 {
        banners.push(std::iter::repeat_n(["确认来源", "重新选择…"], unverified_rows).flatten().collect());
    }
    json!({
        "save": !ro && v.conflict.is_none(),
        "save_as": true,
        "undo": v.can_undo && !ro,
        "redo": v.can_redo && !ro,
        "export": v.plan_error.is_none() && v.offline.is_empty() && v.changed.is_empty() && v.unverified.is_empty() && !no_source,
        "banners": banners,
    })
}

fn row(step: &str, v: &ProjectView, d: &Path, note: Value) -> Value {
    let p = &v.project;
    let prompt = json!({
        "recovery": v.recovery.as_ref().map(|r| json!({"kind": if r.error.is_some() { "error" } else if r.source_conflict.is_some() { "source_conflict" } else { "newer_draft" },
            "text": r.source_conflict.clone().or(r.error.clone()), "segments": r.segments})),
        "conflict": v.conflict, "read_only": v.read_only_reason, "save_issue": v.save_issue,
    });
    let mut view = serde_json::to_value(v).unwrap();
    // 规范化：临时目录 → 固定前缀，草稿时间戳归零（e2e 只看结构）
    let s = view.to_string().replace(&d.to_string_lossy().replace('\\', "\\\\").to_string(), "D:/B矩阵");
    view = serde_json::from_str(&s).unwrap();
    if let Some(r) = view.get_mut("recovery").and_then(|r| r.as_object_mut()) {
        r.insert("autosave_ms".into(), json!(0));
        r.insert("file_ms".into(), json!(0));
        r.insert("key".into(), json!("k"));
    }
    json!({
        "step": step,
        "project_id": p.id,
        "name": p.name,
        "path": v.path.as_ref().map(|x| Path::new(x).file_name().unwrap().to_string_lossy().into_owned()),
        "revision": v.revision,
        "segments": p.timeline.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        "locked": p.timeline.iter().filter(|s| s.locked).map(|s| s.id.clone()).collect::<Vec<_>>(),
        "dirty": v.dirty,
        "prompt": prompt,
        "expect_ui": expect_ui(v),
        "note": note,
        "view": view,
    })
}

/// 夹具比对用的投影（不含规范化后仍可能随环境变化的细节）
fn projection(r: &Value) -> Value {
    json!({"step": r["step"], "project_id": r["project_id"], "revision": r["revision"], "segments": r["segments"], "locked": r["locked"], "dirty": r["dirty"],
        "recovery": r["prompt"]["recovery"]["kind"], "conflict": r["prompt"]["conflict"].is_string(), "read_only": r["prompt"]["read_only"].is_string(),
        "expect_ui": r["expect_ui"]})
}

#[test]
fn cmd_b_workbench_flow_matrix() {
    let d = tmp("b-matrix");
    let p = d.join("工程 A.vmproj");
    let ps = p.to_string_lossy().to_string();
    let mut rows = Vec::new();
    // 会话 0：A 保存（第 1 段锁定）
    let a = ProjectV1::from_json(SAMPLE).unwrap();
    let aid = a.id.clone();
    let st = state(&d);
    st.projects.lock().unwrap().insert(aid.clone(), ProjectSlot::new(EditSession::new(a.clone()), None, true));
    let r0 = cmd_view(&st, &aid).revision;
    let seg1 = a.timeline[0].id.clone();
    apply_edit_inner(&st, aid.clone(), r0, Edit::SetLocked { segment_id: seg1.clone(), locked: true }).unwrap();
    let v = save_project_inner(&st, aid.clone(), Some(ps.clone()), None).unwrap();
    rows.push(row("A_saved", &v, &d, json!("新建并保存 A，第 1 段锁定")));
    // 草稿 D1：删掉第 3 段（自动保存），崩溃
    cmd_edit_autosave(&st, &aid, Edit::Remove { segment_id: a.timeline[2].id.clone() });
    let d1 = cmd_view(&st, &aid).project;
    drop(st);
    // 会话 1：重启 → 打开 A → 发现更新的草稿 → 直接恢复 → 保存
    let st = state(&d);
    let v = open_project_inner(&st, ps.clone()).unwrap();
    assert!(v.recovery.as_ref().is_some_and(|r| r.source_conflict.is_none() && r.error.is_none()), "{:?}", v.recovery);
    rows.push(row("restart_open_newer_draft", &v, &d, json!("崩溃重启后打开：提示有更新的草稿")));
    let v = resolve_recovery_inner(&st, aid.clone(), "restore".into(), Some(v.revision)).unwrap();
    assert_eq!(v.project.timeline, d1.timeline);
    assert!(v.conflict.is_none() && v.dirty);
    rows.push(row("direct_restore", &v, &d, json!("恢复草稿：内容 = D1，可直接保存")));
    let v = save_project_inner(&st, aid.clone(), None, Some(v.revision)).unwrap();
    assert_eq!(ProjectV1::from_json(&std::fs::read_to_string(&p).unwrap()).unwrap().timeline, d1.timeline);
    rows.push(row("saved_after_restore", &v, &d, json!("保存：原路径写入 D1")));
    // 草稿 D2（基于已保存的 D1）：把第 2 段拆成两段（第 1 段锁定不能移动），崩溃
    let s2 = d1.timeline[1].clone();
    cmd_edit_autosave(&st, &aid, Edit::Split { segment_id: s2.id.clone(), at_pts: (s2.in_pts + s2.out_pts) / 2, new_id: "seg-2b".into() });
    let d2 = cmd_view(&st, &aid).project;
    drop(st);
    // 外部程序把工程改成同 ID 的 A′
    let mut ap = ProjectV1::from_json(&std::fs::read_to_string(&p).unwrap()).unwrap();
    ap.name = Some("外部程序改过（同 ID）".into());
    std::fs::write(&p, ap.to_json_pretty()).unwrap();
    let disk = std::fs::read(&p).unwrap();
    // 会话 2：打开 A′ → 来源冲突提示 → 稍后处理（草稿保留在待恢复列表）
    let st = state(&d);
    let v = open_project_inner(&st, ps.clone()).unwrap();
    assert!(v.recovery.as_ref().is_some_and(|r| r.source_conflict.is_some()), "{:?}", v.recovery);
    assert_eq!(v.project.name, ap.name, "打开的是磁盘上的 A′");
    rows.push(row("open_changed_same_id", &v, &d, json!("外部同 ID 改盘后打开：草稿 D2 来源不可靠")));
    let v = resolve_recovery_inner(&st, aid.clone(), "later".into(), Some(v.revision)).unwrap();
    let key = drafts(&st).list_pending().into_iter().find(|x| x.project_id == aid).expect("稍后处理保留草稿").key;
    rows.push(row("later_keeps_pending", &v, &d, json!({"pending": drafts(&st).list_pending().len()})));
    drop(st);
    // 会话 3：重启后从待恢复列表重开 → 查看草稿 → 保存被拒绝（原字节不变）→ 另存副本可重开
    let st = state(&d);
    let v = reopen_pending_inner(&st, key.clone()).unwrap();
    assert!(v.recovery.as_ref().is_some_and(|r| r.source_conflict.is_some()));
    rows.push(row("reopen_pending_after_restart", &v, &d, json!("稍后重开：仍标出来源不可靠")));
    let v = resolve_recovery_inner(&st, aid.clone(), "restore".into(), Some(v.revision)).unwrap();
    assert_eq!(v.project.timeline, d2.timeline);
    assert!(v.conflict.is_some());
    let e = save_project_inner(&st, aid.clone(), None, Some(v.revision)).unwrap_err();
    assert_eq!(e.code, "SAVE_CONFLICT");
    assert_eq!(std::fs::read(&p).unwrap(), disk, "原字节不变");
    rows.push(row("view_draft_save_blocked", &v, &d, json!({"save_error": e.code})));
    let copy = {
        let g = st.projects.lock().unwrap();
        vm_library::workspace::save_as_copy(g.get(&aid).unwrap(), "b-copy", "副本")
    };
    st.projects.lock().unwrap().insert("b-copy".into(), copy);
    let cv = save_project_inner(&st, "b-copy".into(), None, None).unwrap();
    rows.push(row("save_as_copy", &cv, &d, json!("另存为新工程：新路径，原文件不变")));
    assert_eq!(std::fs::read(&p).unwrap(), disk);
    let re = state(&d);
    let rv = open_project_inner(&re, cv.path.clone().unwrap()).unwrap();
    assert_eq!(rv.project.timeline, d2.timeline, "另存副本可重开且是 D2");
    rows.push(row("reopen_copy", &rv, &d, json!("重开副本")));
    drop(st);
    drop(re);
    // 异 ID：原路径换成另一个工程 B → 打开得到 B，A 的草稿不提供给 B，仍在列表
    let mut b = ap.clone();
    b.id = "proj-other-b".into();
    b.name = Some("另一个工程 B".into());
    std::fs::write(&p, b.to_json_pretty()).unwrap();
    let st = state(&d);
    let v = open_project_inner(&st, ps.clone()).unwrap();
    assert_eq!(v.project.id, "proj-other-b");
    assert!(v.recovery.is_none(), "A 的草稿不能套到 B 上：{:?}", v.recovery);
    assert!(drafts(&st).list_pending().iter().any(|x| x.project_id == aid), "A 的草稿仍可找回");
    rows.push(row("different_id_at_path", &v, &d, json!({"pending_for_a": true})));
    drop(st);
    // 只读：另一份工程崩溃后，归档失败 → 只读打开；去掉故障后重试归档恢复可写
    let d3 = d.join("只读");
    std::fs::create_dir_all(&d3).unwrap();
    let (a3, _c3, p3) = super::tests::cmd_crash_with_c(&d3);
    std::env::set_var("VM_FAIL_ARCHIVE", "1");
    let st = state(&d3);
    let v = open_project_inner(&st, p3.to_string_lossy().into());
    std::env::remove_var("VM_FAIL_ARCHIVE");
    let v = v.unwrap();
    assert!(v.read_only, "归档失败 → 只读");
    assert_eq!(save_project_inner(&st, a3.id.clone(), None, None).unwrap_err().code, "READ_ONLY");
    rows.push(row("read_only_archive_failed", &v, &d, json!("草稿未能归档：只读，可重试归档或另存")));
    let v = resolve_recovery_inner(&st, a3.id.clone(), "retry_archive".into(), None).unwrap();
    assert!(!v.read_only);
    rows.push(row("retry_archive_ok", &v, &d, json!("重试归档成功：可写，出现恢复选择")));

    // 夹具：写出（更新流程）或比对
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/e2e/fixtures/b-matrix.json");
    let doc = json!({"generated_by": "commands::tests_b::cmd_b_workbench_flow_matrix", "rows": rows});
    if let Some(o) = std::env::var_os("VM_B_FIXTURE_OUT") {
        std::fs::write(o, serde_json::to_string_pretty(&doc).unwrap() + "\n").unwrap();
    } else {
        let committed: Value =
            serde_json::from_str(&std::fs::read_to_string(&fixture).expect("缺少 ui/e2e/fixtures/b-matrix.json")).unwrap();
        let a: Vec<Value> = committed["rows"].as_array().unwrap().iter().map(projection).collect();
        let b: Vec<Value> = rows.iter().map(projection).collect();
        assert_eq!(a.len(), b.len(), "步骤数与夹具不一致");
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x, y, "与 e2e 夹具不一致（命令层行为变了就要重新生成夹具并让 e2e 复核）");
        }
    }
    if let Some(e) = std::env::var_os("VM_EVIDENCE_DIR") {
        let e = PathBuf::from(e);
        std::fs::create_dir_all(&e).unwrap();
        let slim: Vec<Value> = rows
            .iter()
            .map(|r| {
                let mut r = r.clone();
                r.as_object_mut().unwrap().remove("view");
                r
            })
            .collect();
        std::fs::write(e.join("b-workbench-matrix.json"), serde_json::to_string_pretty(&json!({"rows": slim})).unwrap()).unwrap();
    }
}

#[test]
fn cmd_b_kills_template_insufficient_supplement_lock_batch_undo_reopen() {
    let t = tools();
    let d = tmp("b-kills");
    let lib = d.join("素材");
    let more = d.join("补选");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::create_dir_all(&more).unwrap();
    gen_src(&t, &lib.join("三杀 甲.mp4"), 320, 180, 10, 0x60, &[], &[]);
    gen_src(&t, &lib.join("四杀 乙.mp4"), 320, 180, 10, 0x90, &[], &[]);
    gen_src(&t, &more.join("五杀 丙.mp4"), 320, 180, 10, 0xc0, &[], &[]);
    let st = state(&d);
    let mut stm = st;
    stm.tools = Some(t.clone());
    let st = stm;
    scan_dir(&st, &lib);
    let anchor = |st: &AppState, f: &str| {
        let cid = pick(st, f);
        vm_library::annotate::set(
            &st.db.lock().unwrap(),
            &cid,
            &vm_library::annotate::AnnotationChange { anchor_ms: Some(Some(6000)), ..Default::default() },
        )
        .unwrap();
        cid
    };
    let c3 = anchor(&st, "三杀 甲.mp4");
    let c4 = anchor(&st, "四杀 乙.mp4");
    st.reload_index().unwrap();
    let mut log = Vec::new();
    // 素材不足：缺五杀 → 不完整，第 3 槽给出补选提示，草稿只有两段
    let dv = draft_template_inner(
        &st,
        DraftReq { template_id: "kills-18".into(), clip_ids: vec![c3.clone(), c4.clone()], base_project: None, aspect: None },
    )
    .unwrap();
    assert!(!dv.complete);
    let miss = serde_json::to_value(&dv.slots).unwrap();
    assert_eq!(miss[2]["status"], "missing", "{miss}");
    assert!(miss[2]["reason"].as_str().unwrap().contains("补选"), "{miss}");
    assert_eq!(dv.project.project.timeline.len(), 2);
    let pid = dv.project.id.clone();
    log.push(json!({"step": "insufficient", "complete": dv.complete, "slots": miss, "segments": dv.project.project.timeline.len()}));
    // 锁定第 1 段
    let s1 = dv.project.project.timeline[0].clone();
    let v = apply_edit_inner(&st, pid.clone(), dv.project.revision, Edit::SetLocked { segment_id: s1.id.clone(), locked: true }).unwrap();
    let base_before = v.project.clone();
    let base_rev = v.revision;
    // 补选：加入五杀素材后按原工程重跑 → 完整；锁定段原样保留；原工程不变；结果是新工程
    scan_dir(&st, &more);
    let c5 = anchor(&st, "五杀 丙.mp4");
    st.reload_index().unwrap();
    let dv2 = draft_template_inner(
        &st,
        DraftReq { template_id: "kills-18".into(), clip_ids: vec![c3, c4, c5], base_project: Some(pid.clone()), aspect: None },
    )
    .unwrap();
    assert!(dv2.complete, "{:?}", dv2.slots);
    let np = &dv2.project.project;
    assert_ne!(dv2.project.id, pid, "重跑生成新工程，不改原工程");
    let kept = np.timeline.iter().find(|s| s.locked).expect("锁定段保留");
    assert_eq!((kept.in_pts, kept.out_pts), (s1.in_pts, s1.out_pts));
    assert_eq!(np.media(&kept.media_id).unwrap().path, base_before.media(&s1.media_id).unwrap().path);
    assert_eq!(serde_json::to_value(&dv2.slots).unwrap()[0]["status"], "locked");
    assert_eq!(RenderPlan::compile(np).unwrap().total_frames, 1080, "补齐后 18 秒 1080 帧");
    {
        let g = st.projects.lock().unwrap();
        let o = g.get(&pid).unwrap();
        assert_eq!((o.session.revision(), o.session.project()), (base_rev, &base_before), "原工程未被改动");
    }
    log.push(json!({"step": "supplement_rerun", "complete": dv2.complete, "locked_kept": kept.id, "new_project": dv2.project.id, "frames": 1080}));
    // 批量操作失败不改项目：一条合法 + 一条引用不存在的片段 → 整批拒绝；改锁定段的批量 → 拒绝
    let nid = dv2.project.id.clone();
    let before = cmd_view(&st, &nid);
    let s2 = np.timeline[1].clone();
    let bad = Edit::Batch {
        edits: vec![
            Edit::SetRange { segment_id: s2.id.clone(), in_pts: s2.in_pts, out_pts: s2.out_pts - 1000 },
            Edit::Remove { segment_id: "不存在".into() },
        ],
    };
    let e1 = apply_edit_inner(&st, nid.clone(), before.revision, bad).unwrap_err();
    let lockbad = Edit::Batch {
        edits: vec![
            Edit::Remove { segment_id: s2.id.clone() },
            Edit::SetRange { segment_id: kept.id.clone(), in_pts: kept.in_pts, out_pts: kept.out_pts - 1000 },
        ],
    };
    let e2 = apply_edit_inner(&st, nid.clone(), before.revision, lockbad).unwrap_err();
    let after = cmd_view(&st, &nid);
    assert_eq!(
        (after.revision, &after.project, after.can_undo),
        (before.revision, &before.project, before.can_undo),
        "批量失败：工程、revision、撤销栈都不变"
    );
    log.push(json!({"step": "batch_fail_no_change", "errors": [e1.code, e2.code], "revision": after.revision}));
    // 撤销重做后保存重开：内容等于重做后的状态
    let v = apply_edit_inner(&st, nid.clone(), after.revision, Edit::Remove { segment_id: s2.id.clone() }).unwrap();
    let removed = v.project.timeline.clone();
    let v = undo_project_inner(&st, nid.clone(), v.revision).unwrap();
    assert_eq!(v.project.timeline, np.timeline);
    let v = redo_project_inner(&st, nid.clone(), v.revision).unwrap();
    assert_eq!(v.project.timeline, removed);
    let sv = save_project_inner(&st, nid.clone(), Some(d.join("速剪.vmproj").to_string_lossy().into()), Some(v.revision)).unwrap();
    let st2 = state(&d);
    let re = open_project_inner(&st2, sv.path.clone().unwrap()).unwrap();
    assert_eq!(re.project.timeline, removed, "重开后是重做后的内容");
    assert!(re.project.timeline.iter().any(|s| s.locked && s.id == kept.id), "锁定状态随工程保存");
    log.push(json!({"step": "undo_redo_save_reopen", "segments": re.project.timeline.iter().map(|s| (s.id.clone(), s.locked)).collect::<Vec<_>>(), "can_undo_after_reopen": re.can_undo}));
    if let Some(e) = std::env::var_os("VM_EVIDENCE_DIR") {
        let e = PathBuf::from(e);
        std::fs::create_dir_all(&e).unwrap();
        std::fs::write(e.join("b-kills-template.json"), serde_json::to_string_pretty(&json!({"steps": log})).unwrap()).unwrap();
    }
}
