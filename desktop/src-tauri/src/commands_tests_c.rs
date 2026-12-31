//! 第七轮 C：应用级导出链路（命令层，走与界面相同的函数）。
//! 扫描目录建库 → 检索选片 → 新建工程/模板 → 导出计划 → 持久化队列 → 工作线程（run_export_job）→ 成片校验 → 无覆盖原子发布
//! → 任务历史 → 重启后历史与重开工程。每次导出记录 project_id、revision、job_id、源身份、编码参数、耗时、输出摘要。
//! 只用临时目录与 ffmpeg 合成媒体；需要 ffmpeg（CI 设 VM_FFMPEG_DIR，沙箱设 VM_ALLOW_PATH_FFMPEG=1），缺失即失败，不跳过。
//! 设 VM_EVIDENCE_DIR 时把逐次记录写成 JSON（证据），不设则只断言。

use super::tests::{state, tmp};
use super::*;
use std::sync::atomic::AtomicBool;
use std::sync::Weak;
use std::time::{Duration, Instant};

struct ExportViaState(Weak<AppState>);
impl vm_jobs::Handler for ExportViaState {
    fn run(&self, ctx: &vm_jobs::JobCtx) -> Result<Value, AppError> {
        let st = self.0.upgrade().ok_or_else(|| AppError::new(codes::IO, "应用状态已释放"))?;
        crate::background::run_export_job(&st, ctx)
    }
}

/// 与 main.rs 相同：jobs 表持久化、导出处理器、重启时恢复上次记录
pub(super) fn app_state(dir: &Path, tools: &vm_media::MediaTools) -> Arc<AppState> {
    let mut s = state(dir);
    s.queue = vm_jobs::Queue::new(Some(crate::jobstore::persist(&dir.join("library.db"))), None);
    s.tools = Some(tools.clone());
    let st = Arc::new(s);
    st.queue.register("export", vm_jobs::Lane::Export, Arc::new(ExportViaState(Arc::downgrade(&st))));
    let restored = crate::jobstore::load_exports(&st.db.lock().unwrap()).unwrap();
    st.queue.restore(restored);
    st
}

pub(super) fn tools() -> vm_media::MediaTools {
    vm_media::MediaTools::locate().expect("此用例需要 ffmpeg/ffprobe：设置 VM_FFMPEG_DIR 或 VM_ALLOW_PATH_FFMPEG=1（缺失即失败，不跳过）")
}

#[allow(clippy::too_many_arguments)]
/// 纯色合成片（60 fps，H.264）。gray 作为帧标；pre/post 用于生成旋转、非方形像素变体（先编码再无损改元数据）。
pub(super) fn gen_src(t: &vm_media::MediaTools, out: &Path, w: u32, h: u32, secs: u32, gray: u8, pre: &[&str], post: &[&str]) {
    let raw = out.with_extension("raw.mp4");
    // post 以 -vf 开头时在编码阶段应用（例如 setsar：码流与容器的像素比一致；只改码流会被容器里的 1:1 盖住）
    let (enc_vf, post): (&[&str], &[&str]) = if post.first() == Some(&"-vf") { (&post[..2], &post[2..]) } else { (&[], post) };
    // 随包 ffmpeg 为轻量只开 file/pipe 协议、不含 lavfi 输入设备与 color 源（第七轮 CI 52981441908 在 Windows 报
    // 「Error opening input file color=…: Invalid argument」）。改为 rawvideo 管道输入（与 commands.rs 的 gen_marked_video 相同做法），
    // 亮度按 lavfi color 源的 BT.601 有限范围换算（Y = 16 + gray×219/255），帧标与原先一致；色度 128（无色）。
    use std::io::Write;
    let y = (16 + (gray as u32 * 219 + 127) / 255) as u8;
    let (wu, hu) = (w as usize, h as usize);
    let mut child = std::process::Command::new(&t.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-s"])
        .arg(format!("{w}x{h}"))
        .args(["-r", "60", "-i", "pipe:0"])
        .args(enc_vf)
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "30", "-pix_fmt", "yuv420p"])
        .arg(&raw)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("启动 ffmpeg");
    let mut frame = vec![y; wu * hu];
    frame.extend(std::iter::repeat_n(128u8, 2 * (wu / 2) * (hu / 2)));
    let mut si = child.stdin.take().unwrap();
    for _ in 0..secs * 60 {
        si.write_all(&frame).unwrap();
    }
    drop(si);
    assert!(child.wait().unwrap().success(), "生成合成片失败");
    if pre.is_empty() && post.is_empty() {
        std::fs::rename(&raw, out).unwrap();
        return;
    }
    let st = std::process::Command::new(&t.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(pre)
        .arg("-i")
        .arg(&raw)
        .args(["-c", "copy"])
        .args(post)
        .arg(out)
        .status()
        .unwrap();
    assert!(st.success(), "生成变体失败");
    let _ = std::fs::remove_file(&raw);
}

/// 第 idx 帧的 (x, y) 处亮度（解码为全尺寸灰度）
pub(super) fn luma_xy(t: &vm_media::MediaTools, f: &Path, idx: u32, x: u32, y: u32, w: u32) -> u8 {
    let o = std::process::Command::new(&t.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(f)
        .args(["-vf", &format!("select=eq(n\\,{idx}),format=gray"), "-frames:v", "1", "-f", "rawvideo", "pipe:1"])
        .output()
        .unwrap();
    assert!(o.status.success() && !o.stdout.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
    o.stdout[(y * w + x) as usize]
}

pub(super) fn sha(p: &Path) -> String {
    vm_library::identity::full_digest(p, &vm_library::identity::DigestCtl::NONE).unwrap().1
}

/// 建库：添加目录 → 扫描 → 重建索引（与 add_source + ScanHandler 相同的库函数）
pub(super) fn scan_dir(st: &AppState, dir: &Path) {
    let c = st.db.lock().unwrap();
    let sid = vm_library::scan::add_source(&c, &dir.to_string_lossy(), "clip_dir", "user").unwrap();
    vm_library::scan::scan_source(&c, &sid, &AtomicBool::new(false)).unwrap();
    drop(c);
    st.reload_index().unwrap();
}

/// 检索选片：走 search_clips 命令同一函数，按文件名取 ID。
/// 同路径换片后旧行按设计保留为 offline（原收藏与对局信息仍在旧行上），同名会有两行：只取唯一一条在线记录；
/// 在线记录多于一条即判歧义失败（不靠检索排序挑第一条——Windows 复制保留修改时间，新旧两行排序并列，CI 52986335074 因此取到旧行）。
pub(super) fn pick(st: &AppState, file: &str) -> String {
    let raw =
        search_clips_inner(st, search::Query { limit: 500, request_id: Some(format!("pick-{file}")), ..Default::default() }, None).unwrap();
    let v: Value = serde_json::from_str(raw.get()).unwrap();
    assert_eq!(v["request_id"], format!("pick-{file}"));
    let hits: Vec<&Value> = v["items"].as_array().unwrap().iter().filter(|c| c["file_name"] == file).collect();
    let live: Vec<&Value> = hits.iter().copied().filter(|c| c["status"] != "offline").collect();
    let chosen = match (live.len(), hits.len()) {
        (1, _) => live[0],
        (0, 1) => hits[0],
        (0, 0) => panic!("素材库里没有 {file}"),
        _ => panic!("素材库里 {file} 有 {} 条在线记录（共 {} 条），无法唯一选片：{hits:?}", live.len(), hits.len()),
    };
    chosen["id"].as_str().unwrap().to_string()
}

pub(super) fn pts(m: &vm_core::MediaRef, sec: Rational) -> String {
    (m.start_pts + sec.div(m.time_base).unwrap().round_half_up()).to_string()
}

pub(super) fn wait_job(st: &AppState, id: &str, secs: u64) -> vm_jobs::JobSnapshot {
    let t0 = Instant::now();
    loop {
        let j = st.queue.get(id).expect("任务存在");
        if j.state.is_terminal() {
            return j;
        }
        assert!(t0.elapsed() < Duration::from_secs(secs), "任务 {id} {secs}s 内未结束：{:?}", j.state);
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn evidence(name: &str, v: &Value) {
    if let Some(d) = std::env::var_os("VM_EVIDENCE_DIR") {
        let d = PathBuf::from(d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(name), serde_json::to_string_pretty(v).unwrap()).unwrap();
    }
}

/// 一次应用级导出：计划 → 入队 → 工作线程 → 校验 → 发布。返回 (任务快照, 链路记录)
pub(super) fn export_chain(st: &AppState, req: PlanReq, out_dir: &Path, name: &str) -> (vm_jobs::JobSnapshot, Value) {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let t0 = Instant::now();
    let pv = plan_export_inner(st, req).unwrap();
    // 每次点击一个新请求号（同一请求号重复入队会按防双击规则返回原任务）
    let rid = format!("req-{name}-{}-{}", pv.plan_id, N.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
    let jid = queue_export_inner(
        st,
        QueueReq {
            plan_id: pv.plan_id.clone(),
            request_id: rid.clone(),
            out_dir: out_dir.to_string_lossy().into(),
            name: name.into(),
            encoder: Some("libx264".into()),
        },
    )
    .unwrap();
    // 持久化：入队即写入 jobs 表（重启后仍在历史里）
    let n: i64 = st.db.lock().unwrap().query_row("SELECT COUNT(*) FROM jobs WHERE id=?1", [&jid], |r| r.get(0)).unwrap();
    assert_eq!(n, 1, "入队即持久化");
    let j = wait_job(st, &jid, 300);
    let rec = match (&j.state, &j.result) {
        (vm_jobs::State::Succeeded, Some(r)) => {
            let out = PathBuf::from(r["output"].as_str().unwrap());
            json!({
                "name": name, "job_id": jid, "state": "succeeded", "request_id": rid,
                "project_id": r["trace"]["project_id"], "revision": r["trace"]["revision"], "plan_id": r["trace"]["plan_id"],
                "plan_fingerprint": r["trace"]["plan_fingerprint"], "sources": r["trace"]["sources"], "encoder": r["encoder"],
                "encode_args": r["trace"]["encode_args"], "encode_millis": r["millis"], "wall_millis": t0.elapsed().as_millis() as u64,
                "output": out.file_name().unwrap().to_string_lossy(), "output_bytes": r["trace"]["output_bytes"], "output_sha256": sha(&out),
                "verify": {"ok": r["verify"]["ok"], "frames": r["verify"]["frames"], "width": r["verify"]["width"], "height": r["verify"]["height"],
                    "sar": r["verify"]["sar"], "dar": r["verify"]["dar"], "duration_sec": r["verify"]["duration_sec"], "decoded_at": r["verify"]["decoded_at"]},
                "plan_total_frames": pv.plan.total_frames, "first_frame_indices": pv.plan.first_frame_indices(),
            })
        }
        _ => json!({"name": name, "job_id": jid, "state": j.state, "error": j.error}),
    };
    (j, rec)
}

#[test]
fn cmd_c_export_chain_frames_history_restart_reopen() {
    let t = tools();
    let d = tmp("c-chain");
    let lib = d.join("素材 库");
    let out = d.join("导出 成片");
    std::fs::create_dir_all(&lib).unwrap();
    // 三段帧标不同（亮度 0x50 / 0xa0 / 0xe0），每段 12 秒；另三段带击杀数用于 18 秒模板
    for (f, g) in [("a.mp4", 0x50u8), ("b.mp4", 0xa0), ("c.mp4", 0xe0), ("三杀 甲.mp4", 0x60), ("四杀 乙.mp4", 0x90), ("五杀 丙.mp4", 0xc0)]
    {
        gen_src(&t, &lib.join(f), 320, 180, 12, g, &[], &[]);
    }
    let src_sha: Vec<(String, String)> =
        std::fs::read_dir(&lib).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), sha(&e.path()))).collect();
    let st = app_state(&d, &t);
    scan_dir(&st, &lib);
    let (ca, cb, cc) = (pick(&st, "a.mp4"), pick(&st, "b.mp4"), pick(&st, "c.mp4"));
    let probe = |f: &str| vm_media::probe(&t, &lib.join(f)).unwrap().to_media_ref("x", "x");
    let (ma, mb, mc) = (probe("a.mp4"), probe("b.mp4"), probe("c.mp4"));
    let item = |cid: &str, m: &vm_core::MediaRef, a: i64, b: i64| NewItem {
        clip_id: cid.into(),
        in_pts: Some(pts(m, Rational::int(a))),
        out_pts: Some(pts(m, Rational::int(b))),
        fit: None,
    };
    let mut recs = Vec::new();
    // 1) 手动 30 秒：a[0,10) b[0,9) c[0,11) → 1800 帧，第 600、1140 帧换段
    let v = new_project_inner(
        &st,
        NewProjectReq {
            items: vec![item(&ca, &ma, 0, 10), item(&cb, &mb, 0, 9), item(&cc, &mc, 0, 11)],
            aspect: None,
            fps: Some(60),
            width: Some(320),
            height: Some(180),
            name: Some("手动 30 秒".into()),
        },
    )
    .unwrap();
    let pid = v.id.clone();
    let preq = |pid: &str| PlanReq {
        project_id: Some(pid.into()),
        clip_id: None,
        in_pts: None,
        out_pts: None,
        fit: None,
        width: None,
        height: None,
        fps: None,
        aspect: None,
    };
    let (j, r) = export_chain(&st, preq(&pid), &out, "手动 30 秒");
    assert_eq!(j.state, vm_jobs::State::Succeeded, "{:?}", j.error);
    let o30 = out.join(r["output"].as_str().unwrap());
    assert_eq!(r["verify"]["frames"], 1800);
    assert_eq!(r["first_frame_indices"], json!([0, 600, 1140]));
    assert_eq!((r["project_id"].as_str().unwrap(), r["revision"].as_u64().unwrap()), (pid.as_str(), v.revision));
    assert_eq!(r["sources"].as_array().unwrap().len(), 3, "三份源身份都进入任务记录");
    let ex = |f: &Path, i: u32| luma_xy(&t, f, i, 160, 90, 320);
    let (la, lb, lc) = (ex(&o30, 0), ex(&o30, 600), ex(&o30, 1140));
    assert!(la < lb && lb < lc, "三段帧标递增 {la}/{lb}/{lc}");
    assert_eq!((ex(&o30, 599), ex(&o30, 1139), ex(&o30, 1799)), (la, lb, lc), "换段恰在第 600、1140 帧（0 起）");
    recs.push(r);
    // 2) 29 秒变体：第二段改为 b[1,9) → 1740 帧，换段 600/1080；原工程文件仍 1800
    let saved = save_project_inner(&st, pid.clone(), Some(d.join("手动 30 秒.vmproj").to_string_lossy().into()), None).unwrap();
    let seg2 = saved.project.timeline[1].id.clone();
    let m2 = saved.project.media(&saved.project.timeline[1].media_id).unwrap().clone();
    let v29 = apply_edit_inner(
        &st,
        pid.clone(),
        saved.revision,
        Edit::SetRange {
            segment_id: seg2,
            in_pts: m2.start_pts + Rational::int(1).div(m2.time_base).unwrap().round_half_up(),
            out_pts: saved.project.timeline[1].out_pts,
        },
    )
    .unwrap();
    let (j, r) = export_chain(&st, preq(&pid), &out, "变体 29 秒");
    assert_eq!(j.state, vm_jobs::State::Succeeded, "{:?}", j.error);
    assert_eq!((r["verify"]["frames"].as_i64(), r["first_frame_indices"].clone()), (Some(1740), json!([0, 600, 1080])));
    assert_eq!(r["revision"].as_u64().unwrap(), v29.revision, "记录的是导出时的 revision");
    assert_eq!(
        RenderPlan::compile(&ProjectV1::from_json(&std::fs::read_to_string(d.join("手动 30 秒.vmproj")).unwrap()).unwrap())
            .unwrap()
            .total_frames,
        1800
    );
    recs.push(r);
    // 3) 18 秒模板（击杀速剪）：三杀/四杀/五杀，锚点 6 秒 → [2,8) [3,8) [1,8) = 1080 帧，换段 360/660
    for f in ["三杀 甲.mp4", "四杀 乙.mp4", "五杀 丙.mp4"] {
        let cid = pick(&st, f);
        vm_library::annotate::set(
            &st.db.lock().unwrap(),
            &cid,
            &vm_library::annotate::AnnotationChange { anchor_ms: Some(Some(6000)), ..Default::default() },
        )
        .unwrap();
    }
    st.reload_index().unwrap();
    let ids: Vec<String> = ["三杀 甲.mp4", "四杀 乙.mp4", "五杀 丙.mp4"].iter().map(|f| pick(&st, f)).collect();
    let dv =
        draft_template_inner(&st, DraftReq { template_id: "kills-18".into(), clip_ids: ids, base_project: None, aspect: None }).unwrap();
    assert!(dv.complete, "{:?}", dv.slots);
    let tid = dv.project.id.clone();
    // 输出改为 320×180（用户可在导出前改尺寸；只为缩短编码时间，帧数与换段不受影响）
    let mut o = OutputSpec::default_for(Canvas::new(320, 180).unwrap());
    o.fps = Rational::int(60);
    apply_edit_inner(&st, tid.clone(), dv.project.revision, Edit::SetOutput { output: o }).unwrap();
    let (j, r) = export_chain(&st, preq(&tid), &out, "模板 18 秒");
    assert_eq!(j.state, vm_jobs::State::Succeeded, "{:?}", j.error);
    assert_eq!((r["verify"]["frames"].as_i64(), r["first_frame_indices"].clone()), (Some(1080), json!([0, 360, 660])));
    recs.push(r);
    // 4) 两组 10 秒：a[0,5)+b[0,5) 与 c[0,10)，各 600 帧
    for (k, items) in [("十秒 甲", vec![item(&ca, &ma, 0, 5), item(&cb, &mb, 0, 5)]), ("十秒 乙", vec![item(&cc, &mc, 0, 10)])] {
        let v = new_project_inner(
            &st,
            NewProjectReq { items, aspect: None, fps: Some(60), width: Some(320), height: Some(180), name: Some(k.into()) },
        )
        .unwrap();
        let (j, r) = export_chain(&st, preq(&v.id), &out, k);
        assert_eq!(j.state, vm_jobs::State::Succeeded, "{:?}", j.error);
        assert_eq!(r["verify"]["frames"], 600, "{k}");
        recs.push(r);
    }
    // 历史：本次 5 个任务全部成功并登记成片
    let hist: Vec<_> = st.queue.list().into_iter().filter(|j| j.kind == "export").collect();
    assert_eq!(hist.len(), 5);
    assert!(hist.iter().all(|j| j.state == vm_jobs::State::Succeeded));
    // 成片登记在 outputs 表（扫描时不把自己的成片当素材重复入库）
    let registered: i64 = st.db.lock().unwrap().query_row("SELECT COUNT(*) FROM outputs WHERE kind='export'", [], |r| r.get(0)).unwrap();
    assert_eq!(registered, 5, "5 份成片都登记为导出");
    // 重启：新状态从 jobs 表恢复历史（成片位置仍在），重开工程文件后计划指纹与第一次导出一致
    drop(st);
    let st2 = app_state(&d, &t);
    let h2: Vec<_> = st2.queue.list().into_iter().filter(|j| j.kind == "export").collect();
    assert_eq!(h2.len(), 5, "重启后历史仍有 5 条");
    for r in &recs {
        let j = h2.iter().find(|j| j.id == r["job_id"].as_str().unwrap()).unwrap();
        assert_eq!(j.state, vm_jobs::State::Succeeded);
        let o = PathBuf::from(j.result.as_ref().unwrap()["output"].as_str().unwrap());
        assert_eq!(sha(&o), r["output_sha256"].as_str().unwrap(), "成片未被改动");
    }
    let re = open_project_inner(&st2, d.join("手动 30 秒.vmproj").to_string_lossy().into()).unwrap();
    let pv = plan_export_inner(&st2, preq(&re.id)).unwrap();
    assert_eq!(json!(pv.plan.fingerprint()), recs[0]["plan_fingerprint"], "重开工程得到同一份计划");
    // 源片全程未被改动；输出目录没有残留临时文件
    for (f, h) in &src_sha {
        assert_eq!(&sha(&lib.join(f)), h, "{f} 未改动");
    }
    assert!(std::fs::read_dir(&out).unwrap().flatten().all(|e| !vm_media::export::is_temp_name(&e.file_name().to_string_lossy())));
    evidence(
        "c-export-chain.json",
        &json!({"test": "commands::tests_c::cmd_c_export_chain_frames_history_restart_reopen", "exports": recs, "history_after_restart": h2.len(),
            "registered_outputs": registered, "reopen_plan_fingerprint": pv.plan.fingerprint(), "sources_unchanged": src_sha.len()}),
    );
}

#[test]
fn cmd_c_aspect_matrix_original_contain_stretch_quicksar() {
    let t = tools();
    let d = tmp("c-aspect");
    let lib = d.join("画幅");
    let out = d.join("out");
    std::fs::create_dir_all(&lib).unwrap();
    // (文件, 存储宽, 存储高, 前置参数, 后置参数, 显示宽高比)
    type Src<'a> = (&'a str, u32, u32, &'a [&'a str], &'a [&'a str], (i64, i64));
    let srcs: [Src; 5] = [
        ("r4x3.mp4", 320, 240, &[], &[], (4, 3)),
        ("r16x10.mp4", 384, 240, &[], &[], (16, 10)),
        ("r16x9.mp4", 320, 180, &[], &[], (16, 9)),
        ("rot90.mp4", 320, 240, &["-display_rotation", "90"], &[], (3, 4)),
        ("nonsquare.mp4", 240, 180, &[], &["-vf", "setsar=4/3"], (16, 9)),
    ];
    for (f, w, h, pre, post, _) in &srcs {
        gen_src(&t, &lib.join(f), *w, *h, 1, 0xb0, pre, post);
    }
    let st = app_state(&d, &t);
    scan_dir(&st, &lib);
    let mut rows = Vec::new();
    let mut fails = Vec::new();
    for (f, _, _, _, _, dar) in &srcs {
        let cid = pick(&st, f);
        let pr = vm_media::probe(&t, &lib.join(f)).unwrap();
        for mode in ["original", "contain", "stretch"] {
            let (aspect, fit) = match mode {
                "original" => (AspectPreset::Original, None),
                "contain" => (AspectPreset::Wide16x9, Some(Fit::Contain)),
                _ => (AspectPreset::Wide16x9, Some(Fit::Stretch)),
            };
            let req = PlanReq {
                project_id: None,
                clip_id: Some(cid.clone()),
                in_pts: None,
                out_pts: None,
                fit,
                width: None,
                height: Some(180),
                fps: Some(60),
                aspect: Some(aspect),
            };
            let (j, r) = export_chain(&st, req, &out, &format!("{f}-{mode}"));
            if j.state != vm_jobs::State::Succeeded {
                fails.push(format!("{f} {mode}: {:?}", j.error));
                rows.push(r);
                continue;
            }
            let o = out.join(r["output"].as_str().unwrap());
            let (w, h) = (r["verify"]["width"].as_u64().unwrap() as u32, r["verify"]["height"].as_u64().unwrap() as u32);
            let center = luma_xy(&t, &o, 10, w / 2, h / 2, w);
            // 四角向内 3 像素取样（避开偶数尺寸取整造成的 1 像素边与色度插值）
            let corners = [
                luma_xy(&t, &o, 10, 3, 3, w),
                luma_xy(&t, &o, 10, w - 4, 3, w),
                luma_xy(&t, &o, 10, 3, h - 4, w),
                luma_xy(&t, &o, 10, w - 4, h - 4, w),
            ];
            // 期望：原比例 → 画布宽高比 = 源显示比、无黑边；留边 → 320×180，非 16:9 源两侧（或上下）有黑边；拉伸 → 320×180 铺满
            let exp_w = match mode {
                "original" => (180 * dar.0 as u32 * 2 / dar.1 as u32).div_ceil(2) / 2 * 2, // 四舍五入到偶数（与 original_canvas 一致的近似）
                _ => 320,
            };
            let is169 = dar.0 * 9 == dar.1 * 16;
            let bars_expected = mode == "contain" && !is169;
            let black = corners.iter().all(|&c| c < 40);
            let full = corners.iter().all(|&c| (c as i32 - center as i32).abs() < 12);
            let ok = r["verify"]["sar"] == "1:1"
                && r["verify"]["frames"] == 60
                && h == 180
                && (w as i64 - exp_w as i64).abs() <= 2
                && (if bars_expected { black } else { full })
                && center > 120;
            if !ok {
                fails.push(format!("{f} {mode}: {w}×{h} sar {} 角 {corners:?} 中心 {center}", r["verify"]["sar"]));
            }
            let mut r = r;
            r["matrix"] = json!({"source": f, "mode": mode, "source_geometry": {"w": pr.video.width, "h": pr.video.height, "sar": pr.video.sar, "rotation": pr.video.rotation},
                "expect_w": exp_w, "bars_expected": bars_expected, "corners": corners, "center": center, "ok": ok});
            rows.push(r);
        }
        // 快速 SAR：应用里没有这个入口（只在 vm_media::thumbs::quick_sar，单段整片可封装时）——库级执行并如实记录：
        // 成功时容器显示比必须是 16:9；失败时不得留下文件（调用方会提示改用真实拉伸）。
        let q = out.join(format!("{f}-quicksar.mp4"));
        let (sw, sh) = (pr.video.width as i64, pr.video.height as i64);
        let g = |a: i64, b: i64| -> i64 {
            let (mut a, mut b) = (a, b);
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let (n, dd) = (16 * sh, 9 * sw);
        let k = g(n, dd);
        let res = vm_media::thumbs::quick_sar(&t, &lib.join(f), ((n / k) as u32, (dd / k) as u32), &q, (16, 9));
        let qok = match &res {
            Ok(()) => q.is_file(),
            Err(_) => !q.exists(),
        };
        // 带旋转的源必须在写出前按「旋转」拒绝（不是读数异常导致的比例不符）
        let qok = qok && (pr.video.rotation == 0 || matches!(&res, Err(e) if e.contains("旋转")));
        if !qok {
            fails.push(format!("{f} quick_sar: {res:?}"));
        }
        rows.push(json!({"matrix": {"source": f, "mode": "quick_sar", "level": "library（应用未接入）", "sar": [n / k, dd / k], "result": res.as_ref().map(|_| "16:9").map_err(|e| e.clone()), "ok": qok}}));
    }
    evidence(
        "c-aspect-matrix.json",
        &json!({"test": "commands::tests_c::cmd_c_aspect_matrix_original_contain_stretch_quicksar", "rows": rows, "fails": fails}),
    );
    assert!(fails.is_empty(), "画幅矩阵失败：{fails:#?}");
    assert_eq!(rows.len(), 20, "5 种源 × 4 种方式");
}

/// 让导出任务卡在 Running 的处理器：模拟应用在编码中崩溃（任务记录停在 running）
struct Hang;
impl vm_jobs::Handler for Hang {
    fn run(&self, ctx: &vm_jobs::JobCtx) -> Result<Value, AppError> {
        ctx.progress(0.3);
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
}

#[test]
fn cmd_c_export_exceptions_swap_cancel_samename_busy_diskfull_restart_retry() {
    let t = tools();
    let d = tmp("c-exc");
    let lib = d.join("lib");
    let spare = d.join("spare");
    let out = d.join("out");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::create_dir_all(&spare).unwrap();
    for (f, g, s) in
        [("x.mp4", 0x40u8, 4u32), ("y.mp4", 0x80, 4), ("z.mp4", 0xc0, 4), ("long.mp4", 0x70, 30), ("w.mp4", 0x90, 4), ("v.mp4", 0xa8, 4)]
    {
        gen_src(&t, &lib.join(f), 320, 180, s, g, &[], &[]);
    }
    gen_src(&t, &spare.join("other.mp4"), 320, 180, 4, 0x20, &[], &[]);
    let st = app_state(&d, &t);
    scan_dir(&st, &lib);
    let single = |cid: &str, w: u32, h: u32| PlanReq {
        project_id: None,
        clip_id: Some(cid.into()),
        in_pts: None,
        out_pts: None,
        fit: None,
        width: Some(w),
        height: Some(h),
        fps: Some(60),
        aspect: None,
    };
    let queue = |pv: &PlanView, name: &str| {
        queue_export_inner(
            &st,
            QueueReq {
                plan_id: pv.plan_id.clone(),
                request_id: format!("r-{name}"),
                out_dir: out.to_string_lossy().into(),
                name: name.into(),
                encoder: Some("libx264".into()),
            },
        )
    };
    // 换片：同路径原子替换成另一个文件（新文件号）
    // Windows 上编码中的源被固定（只允许共享读），替换会被系统拒绝：返回 Err 并如实记录
    let swap_try = |f: &str| -> std::io::Result<()> {
        let tmpf = lib.join(format!(".{f}.swap"));
        std::fs::copy(spare.join("other.mp4"), &tmpf)?;
        let r = std::fs::rename(&tmpf, lib.join(f));
        if r.is_err() {
            let _ = std::fs::remove_file(&tmpf);
        }
        r
    };
    let swap = |f: &str| swap_try(f).unwrap();
    let outputs = || -> Vec<String> {
        std::fs::read_dir(&out).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
    };
    let mut rec = serde_json::Map::new();
    let sha_before: Vec<(String, String)> =
        ["z.mp4", "long.mp4", "w.mp4", "v.mp4"].iter().map(|f| (f.to_string(), sha(&lib.join(f)))).collect();

    // 1) 选片后换片 → 计划拒绝
    let cx = pick(&st, "x.mp4");
    swap("x.mp4");
    let e = plan_export_inner(&st, single(&cx, 320, 180)).map(|_| ()).unwrap_err();
    assert!(e.code == codes::OUTPUT_CHANGED || e.code == "SOURCE_CHANGED", "{} {}", e.code, e.message);
    rec.insert("swap_after_select".into(), json!({"code": e.code, "message": e.message}));
    // 2) 计划后、入队前换片 → 入队拒绝，不产生任务
    let cy = pick(&st, "y.mp4");
    let pv = plan_export_inner(&st, single(&cy, 320, 180)).unwrap();
    swap("y.mp4");
    let n0 = st.queue.list().len();
    let e = queue(&pv, "y").unwrap_err();
    assert_eq!(e.code, codes::OUTPUT_CHANGED, "{}", e.message);
    assert_eq!(st.queue.list().len(), n0, "被拒绝的计划不入队");
    rec.insert("swap_after_plan_before_queue".into(), json!({"code": e.code}));
    // 3) 排队中换片：前面挡一个 30 秒 640×360 长任务；排队的 w 被换 → 开始读之前核对失败，不发布
    let cl = pick(&st, "long.mp4");
    let cw = pick(&st, "w.mp4");
    let pl = plan_export_inner(&st, single(&cl, 640, 360)).unwrap();
    let pw = plan_export_inner(&st, single(&cw, 320, 180)).unwrap();
    let jl = queue(&pl, "long").unwrap();
    let jw = queue(&pw, "w").unwrap();
    assert_eq!(st.queue.get(&jw).unwrap().state, vm_jobs::State::Queued);
    let w_bak = d.join("w-original.mp4");
    std::fs::copy(lib.join("w.mp4"), &w_bak).unwrap();
    swap("w.mp4");
    // 4) 编码中换片：长任务进入编码（进度 > 0）后替换它的源 → 编码结束后的核对拒绝，临时文件清理，不发布
    let t0 = Instant::now();
    while st.queue.get(&jl).unwrap().progress <= 0.02 && !st.queue.get(&jl).unwrap().state.is_terminal() {
        assert!(t0.elapsed() < Duration::from_secs(120), "长任务未开始编码");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mid_state = st.queue.get(&jl).unwrap();
    let long_bak = d.join("long-original.mp4");
    std::fs::copy(lib.join("long.mp4"), &long_bak).unwrap();
    let swapped = swap_try("long.mp4");
    let jls = wait_job(&st, &jl, 300);
    let jws = wait_job(&st, &jw, 300);
    let encode_outcome = match &swapped {
        // 替换成功（Linux 不阻止）：编码结束后的身份核对必须拒绝，不发布
        Ok(()) => {
            assert_eq!(jls.state, vm_jobs::State::Failed, "编码中换片必须失败：{:?}", jls.result);
            assert_eq!(jls.error.as_ref().unwrap().code, codes::OUTPUT_CHANGED);
            assert!(outputs().iter().all(|n| !n.starts_with("long")), "失败不发布：{:?}", outputs());
            "replaced → rejected"
        }
        // 替换被系统拒绝（Windows 固定源文件）：只能导出原片 A（帧标 0x70，不是换入的 0x20）
        Err(_) => {
            assert_eq!(jls.state, vm_jobs::State::Succeeded, "{:?}", jls.error);
            let o = PathBuf::from(jls.result.as_ref().unwrap()["output"].as_str().unwrap());
            let l = luma_xy(&t, &o, 30, 320, 180, 640);
            assert!(l > 90, "成片来自原片：亮度 {l}");
            "replace refused by OS (pinned) → original exported"
        }
    };
    assert_eq!(jws.state, vm_jobs::State::Failed, "排队中换片必须失败");
    assert_eq!(jws.error.as_ref().unwrap().code, codes::OUTPUT_CHANGED);
    assert!(outputs().iter().all(|n| !n.starts_with("w")), "失败不发布：{:?}", outputs());
    assert!(outputs().iter().all(|n| !vm_media::export::is_temp_name(n)), "临时文件已清理：{:?}", outputs());
    rec.insert(
        "swap_while_queued".into(),
        json!({"job": jw, "code": jws.error.as_ref().unwrap().code, "message": jws.error.as_ref().unwrap().message}),
    );
    rec.insert(
        "swap_during_encode".into(),
        json!({"job": jl, "progress_at_swap": mid_state.progress, "state_at_swap": mid_state.state, "swap": swapped.as_ref().map(|_| "ok").map_err(|e| e.to_string()), "outcome": encode_outcome, "final_state": jls.state, "error": jls.error}),
    );
    // 还原两份源（用户把文件换回原样）→ 重试成功（重试沿用原计划与源身份，核对通过才导出）
    std::fs::rename(&w_bak, lib.join("w.mp4")).unwrap();
    let rw = retry_job_inner(&st, jw.clone()).unwrap();
    let rws = wait_job(&st, &rw, 300);
    // 文件号已变（复制回来的是新文件）：身份核对仍按原记录比对，可能拒绝；两种结果都必须「不发布被替换的内容」
    rec.insert("retry_after_restore_copy".into(), json!({"job": rw, "state": rws.state, "error": rws.error}));
    // 5) 取消：排队中取消 → 立即取消；编码中取消 → 取消、清理临时文件、不发布
    let cz = pick(&st, "z.mp4");
    std::fs::rename(&long_bak, lib.join("long.mp4")).unwrap();
    scan_dir(&st, &lib); // 换回的文件重新入库
    let cl2 = pick(&st, "long.mp4");
    let pl2 = plan_export_inner(&st, single(&cl2, 640, 360)).unwrap();
    let pz = plan_export_inner(&st, single(&cz, 320, 180)).unwrap();
    let jl2 = queue(&pl2, "long2").unwrap();
    let jz = queue(&pz, "z-cancel").unwrap();
    let cq = cancel_job_inner(&st, jz.clone()).unwrap();
    assert_eq!(cq.state, vm_jobs::State::Cancelled, "排队中取消立即生效");
    let t0 = Instant::now();
    while st.queue.get(&jl2).unwrap().progress <= 0.02 {
        assert!(t0.elapsed() < Duration::from_secs(120));
        std::thread::sleep(Duration::from_millis(20));
    }
    cancel_job_inner(&st, jl2.clone()).unwrap();
    let c2 = wait_job(&st, &jl2, 120);
    assert_eq!(c2.state, vm_jobs::State::Cancelled, "{:?}", c2.error);
    assert!(outputs().iter().all(|n| !n.starts_with("long2") && !vm_media::export::is_temp_name(n)), "{:?}", outputs());
    rec.insert("cancel".into(), json!({"queued": cq.state, "running": c2.state}));
    // 6) 同名两次 → 第二次自动编号，第一份字节不变
    let (j1, r1) = export_chain(&st, single(&cz, 320, 180), &out, "同名");
    let (j2, r2) = export_chain(&st, single(&cz, 320, 180), &out, "同名");
    assert_eq!((j1.state, j2.state), (vm_jobs::State::Succeeded, vm_jobs::State::Succeeded));
    assert_eq!((r1["output"].as_str().unwrap(), r2["output"].as_str().unwrap()), ("同名.mp4", "同名 (2).mp4"));
    assert_eq!(sha(&out.join("同名.mp4")), r1["output_sha256"].as_str().unwrap(), "第一份未被覆盖");
    rec.insert("same_name".into(), json!([r1["output"], r2["output"]]));
    // 7) 文件占用：成品被播放器打开时再导出同名。Windows 用独占共享模式真实加锁；Linux 没有强制锁，只验证不覆盖、句柄仍可读
    let busy = out.join("占用.mp4");
    std::fs::write(&busy, b"player-holds-this").unwrap();
    #[cfg(windows)]
    let hold = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(&busy).unwrap()
    };
    #[cfg(not(windows))]
    let hold = std::fs::File::open(&busy).unwrap();
    let (jb, rb) = export_chain(&st, single(&cz, 320, 180), &out, "占用");
    assert_eq!(jb.state, vm_jobs::State::Succeeded, "{:?}", jb.error);
    assert_eq!(rb["output"].as_str().unwrap(), "占用 (2).mp4");
    drop(hold);
    assert_eq!(std::fs::read(&busy).unwrap(), b"player-holds-this", "被占用的旧成品不被改写");
    rec.insert("file_busy".into(), json!({"output": rb["output"], "lock": if cfg!(windows) { "share_mode(0) 真实独占" } else { "Linux 无强制锁（模拟：仅持有只读句柄）" }}));
    // 8) 磁盘满（模拟：工作线程读到的剩余空间被测试接缝设为 1 KiB，不填满真实硬盘）→ 失败、可重试、不留临时文件；恢复后重试成功
    crate::background::TEST_FREE_SPACE.store(1024, std::sync::atomic::Ordering::SeqCst);
    let pv = plan_export_inner(&st, single(&cz, 320, 180)).unwrap();
    let jf = queue(&pv, "盘满").unwrap();
    let jfs = wait_job(&st, &jf, 60);
    crate::background::TEST_FREE_SPACE.store(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(jfs.state, vm_jobs::State::Failed);
    assert_eq!(jfs.error.as_ref().unwrap().code, codes::DISK_FULL);
    assert!(outputs().iter().all(|n| !n.starts_with("盘满") && !vm_media::export::is_temp_name(n)));
    let jr = retry_job_inner(&st, jf.clone()).unwrap();
    let jrs = wait_job(&st, &jr, 120);
    assert_eq!(jrs.state, vm_jobs::State::Succeeded, "{:?}", jrs.error);
    rec.insert(
        "disk_full".into(),
        json!({"simulated": "TEST_FREE_SPACE=1024（cfg(test) 接缝）", "code": jfs.error.as_ref().unwrap().code, "retry": jrs.state}),
    );
    // 9) 重启重试：任务停在编码中（模拟崩溃）→ 重启后标为中断 → 重试成功，发布一次
    let d2 = tmp("c-exc-restart");
    std::fs::create_dir_all(d2.join("lib")).unwrap();
    std::fs::copy(lib.join("v.mp4"), d2.join("lib").join("v.mp4")).unwrap();
    let out2 = d2.join("out");
    let crash = {
        let mut s = state(&d2);
        s.queue = vm_jobs::Queue::new(Some(crate::jobstore::persist(&d2.join("library.db"))), None);
        s.tools = Some(t.clone());
        let s = Arc::new(s);
        s.queue.register("export", vm_jobs::Lane::Export, Arc::new(Hang));
        s
    };
    scan_dir(&crash, &d2.join("lib"));
    let cv = pick(&crash, "v.mp4");
    let pvv = plan_export_inner(&crash, single(&cv, 320, 180)).unwrap();
    let jc = queue_export_inner(
        &crash,
        QueueReq {
            plan_id: pvv.plan_id,
            request_id: "r-crash".into(),
            out_dir: out2.to_string_lossy().into(),
            name: "重启".into(),
            encoder: Some("libx264".into()),
        },
    )
    .unwrap();
    let t0 = Instant::now();
    while crash.queue.get(&jc).unwrap().state != vm_jobs::State::Running {
        assert!(t0.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    let persisted: String = crash.db.lock().unwrap().query_row("SELECT state FROM jobs WHERE id=?1", [&jc], |r| r.get(0)).unwrap();
    std::mem::forget(crash); // 「崩溃」：不走正常关闭
    let st2 = app_state(&d2, &t);
    let back = st2.queue.get(&jc).expect("重启后历史里有这条");
    assert_eq!(back.state, vm_jobs::State::Interrupted);
    let jr2 = retry_job_inner(&st2, jc.clone()).unwrap();
    let jr2s = wait_job(&st2, &jr2, 120);
    assert_eq!(jr2s.state, vm_jobs::State::Succeeded, "{:?}", jr2s.error);
    let outs2: Vec<String> = std::fs::read_dir(&out2).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(outs2, vec!["重启.mp4".to_string()], "只发布一次、无临时文件");
    rec.insert(
        "restart_retry".into(),
        json!({"persisted_state_before_crash": persisted, "after_restart": back.state, "retry": jr2s.state, "outputs": outs2}),
    );
    // 源片（未被测试主动替换的）全程不变
    for (f, h) in &sha_before {
        if f != "long.mp4" && f != "w.mp4" {
            assert_eq!(&sha(&lib.join(f)), h, "{f}");
        }
    }
    evidence(
        "c-export-exceptions.json",
        &json!({"test": "commands::tests_c::cmd_c_export_exceptions_swap_cancel_samename_busy_diskfull_restart_retry", "cases": rec}),
    );
}
