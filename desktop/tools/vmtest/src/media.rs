//! Media 组：生成校准片 → 生产 RenderPlan + 随包媒体工具导出 → 独立探测与逐帧解码断言（MED-01～06）。

use crate::calib::{self, Spec};
use crate::report::Report;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use vm_core::project::ProjectV1;
use vm_core::{codes, Fit, Rational, RenderPlan};
use vm_media::encoders::{probe_encoders, Encoder};
use vm_media::export::{run_export, temp_path, ExportRequest};
use vm_media::probe::{frame_index, probe};
use vm_media::MediaTools;

const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");
const EXPECTED: &str = include_str!("../../../tests/fixtures/valmoments/expected.json");

pub struct Ctx {
    pub tools: MediaTools,
    pub dir: PathBuf,
    pub out: PathBuf,
    pub encoder: Encoder,
}

pub fn specs() -> Vec<Spec> {
    vec![
        Spec { id: 'a', width: 960, height: 720, fps: 60, seconds: 33, bg: (70, 40, 110), audio: true, gop: 60 },
        Spec { id: 'b', width: 1440, height: 1080, fps: 60, seconds: 27, bg: (30, 90, 80), audio: true, gop: 300 },
        Spec { id: 'c', width: 1920, height: 1080, fps: 60, seconds: 42, bg: (110, 70, 30), audio: false, gop: 30 },
    ]
}

/// 解码视频为灰度帧序列（原尺寸）。
fn decode_gray(tools: &MediaTools, p: &Path) -> Result<(usize, usize, Vec<Vec<u8>>), String> {
    let pr = probe(tools, p).map_err(|e| e.to_string())?;
    let (w, h) = (pr.video.width as usize, pr.video.height as usize);
    let mut c = tools.ffmpeg_cmd();
    c.args(["-hide_banner", "-loglevel", "error", "-i"]).arg(p).args([
        "-f",
        "rawvideo",
        "-pix_fmt",
        "gray",
        "-fps_mode",
        "passthrough",
        "pipe:1",
    ]);
    c.stdout(Stdio::piped());
    let mut ch = c.spawn().map_err(|e| e.to_string())?;
    let mut so = ch.stdout.take().unwrap();
    let mut frames = Vec::new();
    loop {
        let mut buf = vec![0u8; w * h];
        match so.read_exact(&mut buf) {
            Ok(()) => frames.push(buf),
            Err(_) => break,
        }
    }
    let _ = ch.wait();
    Ok((w, h, frames))
}

fn decode_pcm(tools: &MediaTools, p: &Path) -> Result<Vec<i16>, String> {
    let mut c = tools.ffmpeg_cmd();
    c.args(["-hide_banner", "-loglevel", "error", "-i"]).arg(p).args(["-vn", "-f", "s16le", "-ac", "2", "-ar", "48000", "pipe:1"]);
    let o = tools.run(c, "ffmpeg").map_err(|e| e.to_string())?;
    Ok(o.stdout.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
}

/// 用同一 filter_complex 渲染编码前 PCM（WAV），核对采样数与静音。
fn pre_encode_pcm(tools: &MediaTools, plan: &RenderPlan, wav: &Path) -> Result<Vec<i16>, String> {
    let mut c = tools.ffmpeg_cmd();
    c.args(["-hide_banner", "-loglevel", "error", "-y"]);
    c.args(vm_media::compile::input_args(plan));
    c.arg("-filter_complex").arg(vm_media::compile::filter_graph(plan, false));
    c.args(["-map", "[aout]", "-c:a", "pcm_s16le", "-f", "wav"]).arg(wav);
    c.args(["-map", "[vout]", "-f", "null", "-"]);
    tools.run(c, "ffmpeg").map_err(|e| e.to_string())?;
    let b = std::fs::read(wav).map_err(|e| e.to_string())?;
    // 跳过 WAV 头，找 data 块
    let pos = b.windows(4).position(|w| w == b"data").ok_or("WAV 无 data")? + 8;
    Ok(b[pos..].chunks_exact(2).map(|x| i16::from_le_bytes([x[0], x[1]])).collect())
}

fn onsets(pcm: &[i16]) -> Vec<f64> {
    // 左声道，阈值 3000，前面至少 0.3 秒安静
    let mut out = Vec::new();
    let mut quiet = 48000usize;
    for (i, fr) in pcm.chunks_exact(2).enumerate() {
        if fr[0].unsigned_abs() > 3000 {
            if quiet >= 14400 {
                out.push(i as f64 / 48000.0);
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    out
}

/// 把样例工程换算到实测时间基（按秒精确换算），路径改成生成的校准片。
fn project_for(ctx: &Ctx) -> Result<ProjectV1, String> {
    let mut p = ProjectV1::from_json(SAMPLE).map_err(|e| e.to_string())?;
    let orig = p.clone();
    for m in p.media.iter_mut() {
        let path = ctx.dir.join(format!("{}.mp4", m.id));
        let pr = probe(&ctx.tools, &path).map_err(|e| e.to_string())?;
        let mut r = pr.to_media_ref(&m.id, &path.display().to_string());
        r.extra = m.extra.clone();
        *m = r;
    }
    for s in p.timeline.iter_mut() {
        let om = orig.media(&s.media_id).unwrap();
        let nm = p.media.iter().find(|m| m.id == s.media_id).unwrap();
        let conv = |pts: i64| -> i64 {
            let sec = om.time_base.mul_int(pts - om.start_pts).unwrap();
            nm.start_pts + sec.div(nm.time_base).unwrap().round_half_up()
        };
        s.in_pts = conv(s.in_pts);
        s.out_pts = conv(s.out_pts);
    }
    p.validate().map_err(|e| e.to_string())?;
    Ok(p)
}

pub static TIMINGS: std::sync::Mutex<Vec<(String, u64, f64)>> = std::sync::Mutex::new(Vec::new());

fn export(ctx: &Ctx, p: &ProjectV1, name: &str) -> Result<(RenderPlan, PathBuf), String> {
    let plan = RenderPlan::compile(p).map_err(|e| e.to_string())?;
    let req = ExportRequest {
        plan: &plan,
        encoder: ctx.encoder,
        out_dir: &ctx.out,
        base_name: name,
        job_id: name,
        free_space_override: None,
        guard: None,
    };
    let o = run_export(&ctx.tools, &req, Arc::new(AtomicBool::new(false)), |_, _| {}).map_err(|e| e.to_string())?;
    TIMINGS.lock().unwrap().push((name.to_string(), o.millis, plan.total_duration.to_f64()));
    Ok((plan, o.output))
}

/// 逐帧核对片号与源帧号。返回 (错误帧数, 首个错误描述)。
fn check_frames(ctx: &Ctx, plan: &RenderPlan, out: &Path, src_fps: &[(char, i64)]) -> Result<(usize, String, usize), String> {
    let (w, _h, frames) = decode_gray(&ctx.tools, out)?;
    let mut bad = 0;
    let mut first = String::new();
    for (k, f) in frames.iter().enumerate() {
        let seg = plan.segments.iter().find(|s| (k as i64) >= s.first_frame && (k as i64) < s.first_frame + s.frames);
        let Some(seg) = seg else { continue };
        let id = seg.media_id.chars().next().unwrap();
        let fps = src_fps.iter().find(|x| x.0 == id).map(|x| x.1).unwrap_or(60);
        let want = seg.in_sec.mul_int(fps).unwrap().round_half_up() + (k as i64 - seg.first_frame);
        let l = seg.layout;
        let content = (l.pad_x as usize, l.pad_y as usize, l.scale_w as usize, l.scale_h as usize);
        let got = calib::read_code(f, w, content);
        if got != Some((id, want as u32)) {
            bad += 1;
            if first.is_empty() {
                first = format!("第 {k} 帧 预期 {id}{want} 实际 {got:?}");
            }
        }
    }
    Ok((bad, first, frames.len()))
}

pub fn run(ctx: &Ctx, rep: &mut Report) -> Result<(), String> {
    // 只跑 S3（复现修复前/后对照用）：VM_MEDIA_ONLY=s3；VM_S3_BASELINE=1 时按修复前的行为（只查文件存在、不固定不核对）
    if std::env::var("VM_MEDIA_ONLY").as_deref() == Ok("s3") {
        std::fs::create_dir_all(&ctx.dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&ctx.out).map_err(|e| e.to_string())?;
        return s3_source_swap(ctx, rep);
    }
    if std::env::var("VM_MEDIA_ONLY").as_deref() == Ok("t2") {
        std::fs::create_dir_all(&ctx.dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&ctx.out).map_err(|e| e.to_string())?;
        return t2_legacy_retry(ctx, rep);
    }
    let exp: serde_json::Value = serde_json::from_str(EXPECTED).unwrap();
    let ev = "media-cases.json";
    let fps = [('a', 60i64), ('b', 60), ('c', 60)];

    // ---------- 源片自检
    for s in specs() {
        let p = ctx.dir.join(format!("{}.mp4", s.id));
        let pr = probe(&ctx.tools, &p).map_err(|e| e.to_string())?;
        let dur = pr.video.time_base.mul_int(pr.video.duration_pts).unwrap();
        rep.check(
            &format!("SRC-{}", s.id),
            pr.video.width == s.width
                && pr.video.height == s.height
                && pr.fps() == Rational::int(60)
                && pr.audio.is_some() == s.audio
                && (dur.to_f64() - s.seconds as f64).abs() < 0.05,
            format!("{}×{} 60fps {}s 音轨={}", s.width, s.height, s.seconds, s.audio),
            format!(
                "{}×{} {} {:.3}s 音轨={} tb={}",
                pr.video.width,
                pr.video.height,
                pr.fps(),
                dur.to_f64(),
                pr.audio.is_some(),
                pr.video.time_base
            ),
            ev,
        );
    }

    // ---------- MED-03 手动 30 秒
    let p = project_for(ctx)?;
    let plan = RenderPlan::compile(&p).map_err(|e| e.to_string())?;
    let pcm = pre_encode_pcm(&ctx.tools, &plan, &ctx.out.join("manual-pre.wav"))?;
    let n = pcm.len() / 2;
    let silence_start = 19 * 48000;
    let silent = pcm[silence_start * 2..].iter().all(|v| *v == 0);
    rep.check(
        "MED-03.audio_frames_pre_encode",
        n as i64 == exp["manual"]["audio_frames_before_encoding"].as_i64().unwrap(),
        "1440000",
        n.to_string(),
        ev,
    );
    rep.check(
        "MED-03.silence_frames",
        silent && (n - silence_start) as i64 == exp["manual"]["silence_frames_before_encoding"].as_i64().unwrap(),
        "末段 528000 个采样全部为 0",
        format!("{} 个，全零={silent}", n - silence_start),
        ev,
    );
    let _ = std::fs::remove_file(ctx.out.join("manual-pre.wav"));
    let (plan, out) = export(ctx, &p, "手动 30 秒")?;
    // 性能表建议同质量 5 次：再导出 4 次只计时（含成片校验），结果进 export_timings
    for _k in 2..=5 {
        let (_, o) = export(ctx, &p, "手动 30 秒")?;
        let _ = std::fs::remove_file(&o);
    }
    let rpt = vm_media::verify::verify_output(&ctx.tools, &out, &plan)?;
    rep.check(
        "MED-03.output_stream",
        rpt.ok && rpt.width == 1280 && rpt.height == 720 && rpt.frames == 1800,
        "1280×720 SAR1:1 h264 yuv420p 1800 帧 aac 48k 2ch",
        format!(
            "{}×{} SAR {} DAR {} {} {} {} 帧 {} {}Hz {}ch 问题={:?}",
            rpt.width,
            rpt.height,
            rpt.sar,
            rpt.dar,
            rpt.video_codec,
            rpt.pix_fmt,
            rpt.frames,
            rpt.audio_codec,
            rpt.sample_rate,
            rpt.channels,
            rpt.problems
        ),
        ev,
    );
    // R8：成片校验必须实测到方形像素（未知 SAR 不按 1:1 放行），并解码首尾与每个接缝前后
    rep.check(
        "R8.verify_sar_and_seams",
        rpt.sar == "1:1" && !rpt.sar_unknown && rpt.decoded_at.len() == plan.segments.len() + 1 && rpt.ok,
        "SAR 实测 1:1（非默认值）；解码检查点 = 首 + 尾 + 每个接缝（3 段 → 4 处）；音视频时长 = 30 秒",
        format!(
            "SAR {} 未知={} 检查点 {:?} 视频 {:.3}s 音频 {:.3}s",
            rpt.sar, rpt.sar_unknown, rpt.decoded_at, rpt.video_duration_sec, rpt.audio_duration_sec
        ),
        ev,
    );
    // R8：中段损坏必须被校验发现（复制一份成片，把中间三分之一的数据清零）
    {
        let bad_path = ctx.out.join("中段损坏副本.mp4");
        let mut data = std::fs::read(&out).map_err(|e| e.to_string())?;
        let (a, b) = (data.len() / 3, data.len() * 2 / 3);
        for x in &mut data[a..b] {
            *x = 0;
        }
        std::fs::write(&bad_path, &data).map_err(|e| e.to_string())?;
        let r2 = vm_media::verify::verify_output(&ctx.tools, &bad_path, &plan)?;
        let _ = std::fs::remove_file(&bad_path);
        rep.check(
            "R8.verify_detects_mid_corruption",
            !r2.ok,
            "中段数据损坏的成片不能通过校验",
            format!("通过={} 问题={:?}", r2.ok, r2.problems.iter().take(2).collect::<Vec<_>>()),
            ev,
        );
    }
    let (bad, first, total) = check_frames(ctx, &plan, &out, &fps)?;
    rep.check(
        "MED-03.every_frame_source",
        bad == 0 && total == 1800,
        "1800 帧片号与源帧号全对（含 0/599/600/1139/1140/1799）",
        format!("{total} 帧，错 {bad} {first}"),
        ev,
    );
    rep.check(
        "MED-03.cut_indices",
        plan.first_frame_indices() == vec![0, 600, 1140],
        "[0,600,1140]",
        format!("{:?}", plan.first_frame_indices()),
        ev,
    );
    // 几何：a 拉伸 → 圆环横纵比 ≈ 4/3；c 原生 16:9 → ≈ 1
    let (w, h, frames) = decode_gray(&ctx.tools, &out)?;
    let full = (0, 0, w, h);
    let (dx, dy) = calib::ring_diameters(&frames[300], w, h, full);
    let r1 = dx / dy;
    rep.check(
        "MED-01.stretch_circle_ratio",
        (r1 - 4.0 / 3.0).abs() / (4.0 / 3.0) <= 0.02,
        "4:3 → 16:9 真实拉伸，圆横纵比 1.333±2%",
        format!("{r1:.4}（{dx}×{dy}）"),
        ev,
    );
    let (dx, dy) = calib::ring_diameters(&frames[1500], w, h, full);
    rep.check("MED-01.native169_not_restretched", (dx / dy - 1.0).abs() <= 0.02, "原生 16:9 圆仍圆 1.0±2%", format!("{:.4}", dx / dy), ev);
    let corner_ok = |f: &[u8]| {
        // 四角方块灰度：红≈82 绿≈134 蓝≈62 黄≈200（BT.601 有限范围近似），只要不是底色即可
        let s = h / 9 / 2;
        [(s, s), (w - s, s), (s, h - s), (w - s, h - s)].iter().all(|&(x, y)| f[y * w + x] != f[(h / 2 - 30) * w + w / 2 - 30])
    };
    rep.check(
        "MED-01.four_corners",
        corner_ok(&frames[300]) && corner_ok(&frames[900]) && corner_ok(&frames[1500]),
        "三段四角标记齐全",
        "已逐段采样",
        ev,
    );
    // 声画同步：闪光帧时间 vs 脉冲起点
    let pcm = decode_pcm(&ctx.tools, &out)?;
    let ons = onsets(&pcm);
    let flashes: Vec<f64> = frames.iter().enumerate().filter(|(_, f)| calib::flash_on(f, w, full)).map(|(i, _)| i as f64 / 60.0).collect();
    let mut worst = 0f64;
    let mut matched = 0;
    for fl in flashes.iter().filter(|t| **t < 19.0) {
        if let Some(o) = ons.iter().map(|o| (o - fl).abs()).min_by(|a, b| a.partial_cmp(b).unwrap()) {
            worst = worst.max(o);
            matched += 1;
        }
    }
    rep.check(
        "MED-05.av_sync_manual",
        matched >= 18 && worst <= 0.040,
        "前两段 19 个闪光都有对应脉冲，偏差 ≤40 ms",
        format!("{matched} 个，最大 {:.1} ms", worst * 1000.0),
        ev,
    );
    let tail_noise =
        pcm[(19 * 48000 + 4800) * 2..((30 * 48000 - 4800) * 2).min(pcm.len())].iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    rep.check("MED-05.no_residual_in_silence", tail_noise < 100, "第三段（无声轨）接缝 100ms 后无残音", format!("峰值 {tail_noise}"), ev);
    let dec_n = pcm.len() / 2;
    rep.check(
        "MED-05.encoded_audio_length",
        (dec_n as i64 - 1_440_000).abs() <= 2048,
        "解码后约 1440000（AAC 填充 ≤2048）",
        dec_n.to_string(),
        ev,
    );

    // ---------- 05-B6 变化用例：第二段 [7,15) → 29 秒
    let mut v29 = p.clone();
    {
        let mb = v29.media.iter().find(|m| m.id == "b").unwrap().clone();
        v29.timeline[1].in_pts = mb.start_pts + Rational::int(7).div(mb.time_base).unwrap().round_half_up();
    }
    let (plan29, out29) = export(ctx, &v29, "变化 29 秒")?;
    let (bad, first, total) = check_frames(ctx, &plan29, &out29, &fps)?;
    rep.check(
        "B6.variant_29s",
        total == 1740 && bad == 0 && plan29.first_frame_indices() == vec![0, 600, 1080],
        "29 秒 1740 帧，切镜 600/1080，逐帧正确",
        format!("{total} 帧，切镜 {:?}，错 {bad} {first}", plan29.first_frame_indices()),
        ev,
    );
    rep.check("B6.original_unchanged", RenderPlan::compile(&p).unwrap().total_frames == 1800, "原工程仍 30 秒 1800 帧", "1800", ev);
    let mut cfirst = v29.clone();
    let c = cfirst.timeline.remove(2);
    cfirst.timeline.insert(0, c);
    let (_pc, outc) = export(ctx, &cfirst, "C 在最前")?;
    let pcm = decode_pcm(&ctx.tools, &outc)?;
    let open_peak = pcm[..((11 * 48000 - 4800) * 2)].iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    let later = onsets(&pcm);
    rep.check(
        "B6.c_first_silent_open",
        open_peak < 100 && later.first().map_or(false, |t| (*t - 11.0).abs() < 0.04),
        "开场 11 秒无声，11 秒处恢复脉冲",
        format!("开场峰值 {open_peak}，首个脉冲 {:?}", later.first()),
        ev,
    );

    // ---------- MED-04 模板 18 秒
    let t = &vm_core::template::builtin_templates()[0];
    let man: serde_json::Value = serde_json::from_str(include_str!("../../../tests/fixtures/valmoments/legacy-manifest.json")).unwrap();
    let cands: Vec<vm_core::template::Candidate> = man["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let id = c["id"].as_str().unwrap();
            vm_core::template::Candidate {
                media: p.media(id).unwrap().clone(),
                kills: c["kills_override"].as_u64().or(c["kills"].as_u64()).unwrap() as u8,
                match_key: Some(c["match_id"].as_str().unwrap().into()),
                anchor_sec: c["anchor_sec"].as_i64().map(Rational::int),
                anchor_confirmed: true,
                favorite: c["is_favorite"].as_bool().unwrap(),
                time_ms: c["time_ms"].as_i64(),
            }
        })
        .collect();
    let d = vm_core::template::draft(t, &cands, None, "tpl", p.output.clone());
    let (plan18, out18) = export(ctx, &d.project, "击杀速剪 18 秒")?;
    for _k in 2..=5 {
        let (_, o) = export(ctx, &d.project, "击杀速剪 18 秒")?;
        let _ = std::fs::remove_file(&o);
    }
    let (bad, first, total) = check_frames(ctx, &plan18, &out18, &fps)?;
    rep.check(
        "MED-04.template_18s",
        total == 1080 && bad == 0 && plan18.first_frame_indices() == vec![0, 360, 660],
        "1080 帧，切镜 360/660，区间 [8,14)[7,12)[16,23)",
        format!("{total} 帧，切镜 {:?}，错 {bad} {first}", plan18.first_frame_indices()),
        ev,
    );

    // ---------- 单段等比（两侧各 160 像素）
    let mut con = p.clone();
    con.timeline.truncate(1);
    con.timeline[0].fit = Fit::Contain;
    let ma = con.media("a").unwrap().clone();
    con.timeline[0].out_pts = con.timeline[0].in_pts + Rational::int(2).div(ma.time_base).unwrap().round_half_up();
    let (planc, outc) = export(ctx, &con, "等比")?;
    let (w, h, frames) = decode_gray(&ctx.tools, &outc)?;
    let row = &frames[30][(h / 2) * w..(h / 2 + 1) * w];
    let left_black = row[..158].iter().all(|v| *v < 24);
    let right_black = row[w - 158..].iter().all(|v| *v < 24);
    let content = (160, 0, 960, 720);
    let (dx, dy) = calib::ring_diameters(&frames[30], w, h, content);
    let (bad, first, _) = check_frames(ctx, &planc, &outc, &fps)?;
    rep.check(
        "MED-01.contain_bars",
        left_black && right_black && (dx / dy - 1.0).abs() < 0.02 && bad == 0,
        "等比：左右各 160 像素黑边，圆仍圆，帧号正确",
        format!("左黑={left_black} 右黑={right_black} 圆比 {:.3} 错帧 {bad} {first}", dx / dy),
        ev,
    );

    // ---------- 单片物理拉伸计时：a（960×720）10 秒 → 1280×720；b（1440×1080）10 秒 → 1920×1080
    for (id, w, h) in [("a", 1280u32, 720u32), ("b", 1920, 1080)] {
        let mut one = p.clone();
        one.timeline.retain(|s| s.media_id == id);
        let m = one.media(id).unwrap().clone();
        one.timeline[0].fit = Fit::Stretch;
        one.timeline[0].in_pts = m.start_pts;
        one.timeline[0].out_pts = m.start_pts + Rational::int(10).div(m.time_base).unwrap().round_half_up();
        one.output.width = w;
        one.output.height = h;
        let (pl, out) = export(ctx, &one, &format!("单片拉伸 {id} {w}x{h}"))?;
        let v = vm_media::verify::verify_output(&ctx.tools, &out, &pl)?;
        rep.check(
            &format!("MED-01.single_stretch_{id}"),
            v.ok && v.width == w && v.height == h && v.frames == 600,
            format!("10 秒单片真实拉伸到 {w}×{h}，600 帧，校验通过"),
            format!("{}×{} {} 帧 SAR {} 问题 {:?}", v.width, v.height, v.frames, v.sar, v.problems),
            ev,
        );
        let _ = std::fs::remove_file(&out);
        // 基准表要求同质量 5 次：再导出 4 次只计时（含成片校验），结果进 export_timings
        for k in 2..=5 {
            let (_, o) = export(ctx, &one, &format!("单片拉伸 {id} {w}x{h} #{k}"))?;
            let _ = std::fs::remove_file(&o);
        }
    }

    // ---------- 快速改比例（只改码流 SAR，不重编码；只作为显式选项，不替代真实拉伸）
    {
        let src = ctx.dir.join("a.mp4");
        let q = ctx.out.join("快速改比例.mp4");
        let r = vm_media::thumbs::quick_sar(&ctx.tools, &src, (4, 3), &q, (16, 9));
        let pr = probe(&ctx.tools, &q).ok();
        let ok = r.is_ok()
            && pr.as_ref().map_or(false, |p| p.video.width == 960 && p.video.height == 720 && p.video.sar == Rational::new(4, 3).unwrap());
        rep.check(
            "VM-07.quick_sar",
            ok,
            "960×720 保持像素不重编码，SAR 4:3 → 显示比 16:9（播放器依赖 SAR，兼容性不如真实拉伸）",
            format!(
                "{:?} 像素 {:?} SAR {:?}",
                r.err(),
                pr.as_ref().map(|p| (p.video.width, p.video.height)),
                pr.as_ref().map(|p| p.video.sar)
            ),
            ev,
        );
        let _ = std::fs::remove_file(&q);
    }

    // ---------- 变体：旋转、非方形像素、晚起声、VFR、120fps 长 GOP
    variants(ctx, rep)?;

    // ---------- MED-06 异常
    failures(ctx, rep, &p)?;
    s3_source_swap(ctx, rep)?;
    t2_legacy_retry(ctx, rep)?;
    Ok(())
}

/// 成片首帧缩成 32×18 灰度后的平均亮度（区分 A/B 两种画面）。
fn first_luma(ctx: &Ctx, p: &Path) -> Result<f64, String> {
    luma_at(ctx, p, None)
}

/// 指定位置（距片尾秒数；None=首帧）一帧的平均亮度。
fn luma_at(ctx: &Ctx, p: &Path, from_end: Option<f64>) -> Result<f64, String> {
    let mut c = Command::new(&ctx.tools.ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error"]);
    if let Some(s) = from_end {
        c.arg("-sseof").arg(format!("-{s}"));
    }
    let o = c
        .arg("-i")
        .arg(p)
        .args(["-frames:v", "1", "-vf", "scale=32:18,format=gray", "-f", "rawvideo", "-"])
        .output()
        .map_err(|e| e.to_string())?;
    if o.stdout.len() != 32 * 18 {
        return Err(format!("解码首帧失败：{}", String::from_utf8_lossy(&o.stderr)));
    }
    Ok(o.stdout.iter().map(|&b| b as f64).sum::<f64>() / o.stdout.len() as f64)
}

/// S3：同路径换片。A、B 参数相同、画面不同；在 4 个时点替换（计划后入队前、入队后开始读之前、编码中原子替换、编码中同文件号改写），
/// 结果只能是「导出 A」或「明确拒绝并清理本次临时文件」；稳定源对照组必须正常导出。
fn s3_source_swap(ctx: &Ctx, rep: &mut Report) -> Result<(), String> {
    use vm_library::identity::{capture, check_all, pin, Guard};
    use vm_media::export::GuardPoint;
    let ev = "media-cases.json";
    let sa = Spec { id: 'f', width: 960, height: 720, fps: 60, seconds: 4, bg: (200, 200, 200), audio: true, gop: 60 };
    let sb = Spec { id: 'f', width: 960, height: 720, fps: 60, seconds: 4, bg: (20, 20, 20), audio: true, gop: 60 };
    let a = gen_variant(ctx, &sa, &["-c", "copy"], "s3-A", &[])?;
    let b = gen_variant(ctx, &sb, &["-c", "copy"], "s3-B", &[])?;
    let src = ctx.dir.join("s3-src.mp4");
    let put = |from: &Path| -> Result<(), String> {
        // 原子替换：先写同目录临时文件再改名（新文件号）
        let tmp = ctx.dir.join("s3-src.tmp");
        std::fs::copy(from, &tmp).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &src).map_err(|e| e.to_string())
    };
    let snapshot = |d: &Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    let baseline = std::env::var_os("VM_S3_BASELINE").is_some();
    let run = |job: &str, guards: &[Guard], mid: Option<&dyn Fn()>| -> Result<PathBuf, vm_core::AppError> {
        let guards: &[Guard] = if baseline { &[] } else { guards };
        let p = single_project(ctx, &src, "f", Rational::ZERO, Rational::int(2), Fit::Stretch, 60)
            .map_err(|e| vm_core::AppError::new("TEST", e))?;
        let plan = RenderPlan::compile(&p).unwrap();
        let _pin = pin(guards).map_err(|(m, e)| vm_core::AppError::new(codes::OUTPUT_CHANGED, format!("{m}: {e}")))?;
        let g = |_pt: GuardPoint| -> Result<(), vm_core::AppError> {
            check_all(guards).map_err(|(m, e)| vm_core::AppError::new(codes::OUTPUT_CHANGED, e.message(&m)))
        };
        let fired = std::cell::Cell::new(false);
        let req = ExportRequest {
            plan: &plan,
            encoder: ctx.encoder,
            out_dir: &ctx.out,
            base_name: job,
            job_id: job,
            free_space_override: None,
            guard: if baseline { None } else { Some(&g) },
        };
        run_export(&ctx.tools, &req, Arc::new(AtomicBool::new(false)), |ph, f| {
            if let (Some(m), vm_media::Phase::Running, false) = (mid, ph, fired.get()) {
                if f > 0.05 {
                    fired.set(true);
                    m();
                }
            }
        })
        .map(|o| o.output)
    };
    let guards_now =
        || -> Vec<Guard> { vec![Guard { media_id: "f".into(), path: src.display().to_string(), ident: capture(&src).unwrap() }] };

    // 对照：稳定源正常导出，首帧是 A 的亮画面
    put(&a)?;
    let g = guards_now();
    let ctl = run("s3-control", &g, None);
    let la = match &ctl {
        Ok(o) => first_luma(ctx, o)?,
        Err(_) => -1.0,
    };
    rep.check(
        "S3.stable_control",
        ctl.is_ok() && la > 150.0,
        "源不变：正常导出，画面为 A",
        format!("{:?} 首帧亮度 {la:.0}", ctl.as_ref().map(|_| "成功").map_err(|e| e.code.clone())),
        ev,
    );

    let judge = |rep: &mut Report,
                 id: &str,
                 what: &str,
                 r: Result<PathBuf, vm_core::AppError>,
                 before: Vec<String>,
                 job: &str|
     -> Result<(), String> {
        let tmp_left = vm_media::export::temp_path(&ctx.out, job).exists();
        let (ok, actual) = match r {
            Ok(o) => {
                let l = first_luma(ctx, &o)?;
                let e = luma_at(ctx, &o, Some(0.1))?;
                // 只允许「导出的是 A」：首尾帧都必须是 A 的亮画面
                (l > 150.0 && e > 150.0 && !tmp_left, format!("成功，首帧亮度 {l:.0}、末帧亮度 {e:.0}（A≈200，B≈20）"))
            }
            Err(e) => {
                let after = snapshot(&ctx.out);
                (
                    !tmp_left && after == before,
                    format!("拒绝 {}：{}；临时文件残留={tmp_left}；输出目录不变={}", e.code, e.message, after == before),
                )
            }
        };
        rep.check(id, ok, what, actual, ev);
        Ok(())
    };

    // 1) 计划后、入队前被替换：入队时的核对必须发现
    put(&a)?;
    let g = guards_now();
    put(&b)?;
    let q = if baseline {
        if src.is_file() {
            Ok(())
        } else {
            Err((String::new(), vm_library::identity::Mismatch::Offline))
        }
    } else {
        check_all(&g)
    };
    rep.check("S3.swap_before_queue", q.is_err(), "入队核对发现同路径已换成另一个文件", format!("{:?}", q.map_err(|(_, e)| e)), ev);

    // 2) 入队后、开始读之前被替换（任务带着计划时的身份）
    put(&a)?;
    let g = guards_now();
    put(&b)?;
    let before = snapshot(&ctx.out);
    let r = run("s3-prestart", &g, None);
    judge(rep, "S3.swap_before_read", "开始读取前发现换片：拒绝，不写任何文件", r, before, "s3-prestart")?;

    // 3) 编码中原子替换（新文件号）
    put(&a)?;
    let g = guards_now();
    let before = snapshot(&ctx.out);
    let swap = || {
        let _ = put(&b);
    };
    let r = run("s3-midswap", &g, Some(&swap));
    judge(rep, "S3.swap_during_encode", "编码中原子替换：只能导出 A 或拒绝并清理临时文件", r, before, "s3-midswap")?;

    // 4) 编码中同文件号改写（原地覆盖内容）
    put(&a)?;
    let g = guards_now();
    let before = snapshot(&ctx.out);
    let bb = std::fs::read(&b).map_err(|e| e.to_string())?;
    let rewrite = || {
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).truncate(true).open(&src) {
            use std::io::Write;
            let _ = f.write_all(&bb);
        }
    };
    let r = run("s3-rewrite", &g, Some(&rewrite));
    judge(rep, "S3.rewrite_during_encode", "编码中同文件号改写：只能导出 A 或拒绝并清理临时文件", r, before, "s3-rewrite")?;
    for f in [&src, &a, &b] {
        let _ = std::fs::remove_file(f);
    }
    Ok(())
}

/// T2：旧版或损坏的导出任务重试。完整链路：按旧版结构写入持久化记录（失败、取消、中断）→ 换成同路径同参数的 B
/// （不扫描）→ 「重启」后由任务队列恢复记录 → 点重试（与 retry_job 命令相同的校验）→ 也测绕过命令直接重试，
/// 由后台处理器（与应用相同的 validate_export_request）阻断。记录编码器启动次数、错误码、已有成片校验值与临时文件。
/// VM_T2_BASELINE=1：按修复前规则（缺 guards 退成空数组、只查文件存在）运行，得到修复前对照。
fn t2_legacy_retry(ctx: &Ctx, rep: &mut Report) -> Result<(), String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vm_jobs::{Handler, JobCtx, JobSnapshot, Lane, Queue, State};
    use vm_library::identity::{capture, check_all, pin, validate_export_request, Guard, EXPORT_REQUEST_SCHEMA};
    let ev = "media-cases.json";
    let baseline = std::env::var_os("VM_T2_BASELINE").is_some();
    let sa = Spec { id: 'f', width: 960, height: 720, fps: 60, seconds: 4, bg: (200, 200, 200), audio: true, gop: 60 };
    let sb = Spec { id: 'f', width: 960, height: 720, fps: 60, seconds: 4, bg: (20, 20, 20), audio: true, gop: 60 };
    let a = gen_variant(ctx, &sa, &["-c", "copy"], "t2-A", &[])?;
    let b = gen_variant(ctx, &sb, &["-c", "copy"], "t2-B", &[])?;
    let s1 = ctx.dir.join("t2-src1.mp4");
    let s2 = ctx.dir.join("t2-src2.mp4");
    let put = |from: &Path, to: &Path| -> Result<(), String> {
        let tmp = to.with_extension("tmp");
        std::fs::copy(from, &tmp).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, to).map_err(|e| e.to_string())
    };
    let out = ctx.out.join("t2");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    // 已有成片（上次导出的结果），重试不得覆盖或改动
    let existing = out.join("集锦.mp4");
    std::fs::copy(&a, &existing).map_err(|e| e.to_string())?;
    let existing_sha = vm_library::drafts::sha(&std::fs::read(&existing).map_err(|e| e.to_string())?);
    let listing = |d: &Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    // 两个源的计划（多源导出）
    put(&a, &s1)?;
    put(&a, &s2)?;
    let p1 = single_project(ctx, &s1, "f", Rational::ZERO, Rational::int(1), Fit::Stretch, 60)?;
    let mut p2 = single_project(ctx, &s2, "g", Rational::ZERO, Rational::int(1), Fit::Stretch, 60)?;
    let mut proj = p1.clone();
    p2.timeline[0].id = "seg-2".into();
    proj.media.push(p2.media[0].clone());
    proj.timeline.push(p2.timeline[0].clone());
    let plan = RenderPlan::compile(&proj).map_err(|e| e.to_string())?;
    let guard_of = |m: &str, p: &Path| Guard { media_id: m.into(), path: p.display().to_string(), ident: capture(p).unwrap() };
    let full = vec![guard_of("f", &s1), guard_of("g", &s2)];
    let enc = serde_json::to_value(ctx.encoder).unwrap();
    let od = out.display().to_string();
    // 旧版本（修复前）的持久化结构：没有 schema；最早的版本也没有 guards
    let legacy_v1 = serde_json::json!({"plan": plan, "out_dir": od, "name": "集锦", "encoder": enc});
    let legacy_v2 = serde_json::json!({"plan": plan, "guards": full, "out_dir": od, "name": "集锦", "encoder": enc});
    let cur = |g: serde_json::Value| serde_json::json!({"schema": EXPORT_REQUEST_SCHEMA, "plan": plan, "guards": g, "out_dir": od, "name": "集锦", "encoder": enc});
    let mut dup = full.clone();
    dup.push(full[0].clone());
    let mut wrong = full.clone();
    wrong[1].path = s1.display().to_string();
    let rows: Vec<(&str, State, serde_json::Value)> = vec![
        ("legacy-failed", State::Failed, legacy_v1.clone()),
        ("legacy-cancelled", State::Cancelled, legacy_v1.clone()),
        ("legacy-interrupted", State::Running, legacy_v1.clone()), // 运行中退出 → 重启后为中断
        ("legacy-guards-noschema", State::Failed, legacy_v2),
        ("partial", State::Failed, cur(serde_json::json!([full[0]]))),
        ("null", State::Failed, cur(serde_json::Value::Null)),
        ("empty", State::Failed, cur(serde_json::json!([]))),
        ("garbled", State::Failed, cur(serde_json::json!("not-a-list"))),
        ("wrongtype", State::Failed, cur(serde_json::json!([{"media_id": 7}]))),
        ("duplicate", State::Failed, cur(serde_json::to_value(&dup).unwrap())),
        ("mismatch", State::Failed, cur(serde_json::to_value(&wrong).unwrap())),
        ("current-swapped", State::Failed, cur(serde_json::to_value(&full).unwrap())),
    ];
    // 「持久化」：写成与应用数据库同构的 JSON 记录文件
    let db = out.join("jobs.json");
    let snaps: Vec<JobSnapshot> = rows
        .iter()
        .enumerate()
        .map(|(i, (id, stt, req))| JobSnapshot {
            id: id.to_string(),
            kind: "export".into(),
            lane: Lane::Export,
            state: *stt,
            progress: 0.0,
            request: req.clone(),
            request_key: None,
            result: None,
            error: None,
            retry_of: None,
            seq: i as u64,
            created_ms: i as i64,
            updated_ms: i as i64,
        })
        .collect();
    std::fs::write(&db, serde_json::to_vec(&snaps).unwrap()).map_err(|e| e.to_string())?;
    // 同路径换成 B（同时长、同分辨率、画面不同），不扫描
    put(&b, &s1)?;
    put(&b, &s2)?;

    struct H {
        tools: vm_media::MediaTools,
        encoder: Encoder,
        starts: Arc<AtomicUsize>,
        baseline: bool,
    }
    impl Handler for H {
        fn run(&self, ctx: &JobCtx) -> Result<serde_json::Value, vm_core::AppError> {
            let (plan, guards) = if self.baseline {
                // 修复前：guards 缺失或无法解析时退成空数组，只查文件存在
                let plan: RenderPlan = serde_json::from_value(ctx.request["plan"].clone())
                    .map_err(|e| vm_core::AppError::new(codes::INVALID, e.to_string()))?;
                (plan, serde_json::from_value::<Vec<Guard>>(ctx.request["guards"].clone()).unwrap_or_default())
            } else {
                validate_export_request(&ctx.request).map_err(|e| vm_core::AppError::new("RETRY_BLOCKED", e.message()))?
            };
            let _pin = pin(&guards).map_err(|(m, e)| vm_core::AppError::new(codes::OUTPUT_CHANGED, format!("{m}: {e}")))?;
            let g = |_pt: vm_media::export::GuardPoint| -> Result<(), vm_core::AppError> {
                check_all(&guards).map_err(|(m, e)| vm_core::AppError::new(codes::OUTPUT_CHANGED, e.message(&m)))
            };
            let od = ctx.request["out_dir"].as_str().unwrap_or("").to_string();
            let req = ExportRequest {
                plan: &plan,
                encoder: self.encoder,
                out_dir: Path::new(&od),
                base_name: "集锦",
                job_id: &ctx.id,
                free_space_override: None,
                guard: Some(&g),
            };
            let started = std::cell::Cell::new(false);
            let r = run_export(&self.tools, &req, ctx.cancel_flag(), |ph, _| {
                if matches!(ph, vm_media::Phase::Running) && !started.get() {
                    started.set(true);
                    self.starts.fetch_add(1, Ordering::SeqCst);
                }
            });
            r.map(|o| serde_json::json!({"output": o.output}))
        }
    }
    // 「重启」：新队列从记录恢复
    let starts = Arc::new(AtomicUsize::new(0));
    let q = Queue::new(None, None);
    q.register("export", Lane::Export, Arc::new(H { tools: ctx.tools.clone(), encoder: ctx.encoder, starts: starts.clone(), baseline }));
    let restored: Vec<JobSnapshot> = serde_json::from_slice(&std::fs::read(&db).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    q.restore(restored);
    let wait = |id: &str| -> JobSnapshot {
        for _ in 0..1200 {
            let s = q.get(id).unwrap();
            if s.state.is_terminal() {
                return s;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        q.get(id).unwrap()
    };
    // 与 retry_job 命令相同：先校验持久化请求，再交给队列
    let ui_retry = |id: &str| -> Result<String, vm_core::AppError> {
        let j = q.get(id).unwrap();
        if !baseline {
            validate_export_request(&j.request).map_err(|e| vm_core::AppError::new("RETRY_BLOCKED", e.message()))?;
        }
        q.retry(id)
    };
    let mut detail = Vec::new();
    let mut all_blocked = true;
    let groups: [(&str, &[&str]); 3] = [
        ("T2.legacy_retry_no_guards", &["legacy-failed", "legacy-cancelled", "legacy-interrupted", "legacy-guards-noschema"]),
        ("T2.partial_multi_source_guards", &["partial"]),
        ("T2.malformed_guards", &["null", "empty", "garbled", "wrongtype", "duplicate", "mismatch"]),
    ];
    for (case, ids) in groups {
        let mut ok = true;
        let mut rec = Vec::new();
        for id in ids {
            let st0 = q.get(id).unwrap().state;
            let s0 = starts.load(Ordering::SeqCst);
            // 1) 点重试（命令层）
            let r1 = ui_retry(id);
            let (c1, new1) = match &r1 {
                Ok(n) => (wait(n).error.map(|e| e.code).unwrap_or_else(|| "成功".into()), Some(n.clone())),
                Err(e) => (e.code.clone(), None),
            };
            // 2) 绕过命令直接交给队列（例如旧界面）：后台处理器也必须阻断
            let n2 = q.retry(id).map_err(|e| e.message)?;
            let s2 = wait(&n2);
            let c2 = s2.error.as_ref().map(|e| e.code.clone()).unwrap_or_else(|| "成功".into());
            let started = starts.load(Ordering::SeqCst) - s0;
            let files = listing(&out);
            let sha_now = vm_library::drafts::sha(&std::fs::read(&existing).unwrap_or_default());
            let tmp = files.iter().filter(|f| f.contains(".part") || f.contains("tmp") || f.starts_with('.')).count();
            let blocked = r1.is_err()
                && c2 == "RETRY_BLOCKED"
                && started == 0
                && sha_now == existing_sha
                && tmp == 0
                && files.iter().filter(|f| f.ends_with(".mp4")).count() == 1;
            ok &= blocked;
            let _ = new1;
            rec.push(format!(
                "{id}（原状态 {st0:?}）：点重试→{c1}，直接重试→{c2}，编码器启动 {started}，已有成片未变={}，临时文件 {tmp}",
                sha_now == existing_sha
            ));
        }
        all_blocked &= ok;
        rep.check(case, ok, "无法证明来源：不启动编码、不覆盖已有成片、不留临时文件、提示重新选择素材", rec.join("；"), ev);
        detail.extend(rec);
    }
    // 正对照 1：当前格式完整任务，但源已被换成 B → 读取前核对拒绝（不能导出 B）
    let s0 = starts.load(Ordering::SeqCst);
    let n = ui_retry("current-swapped").map_err(|e| e.message)?;
    let r = wait(&n);
    let swapped_ok = r.state == State::Failed
        && r.error.as_ref().is_some_and(|e| e.code == codes::OUTPUT_CHANGED)
        && starts.load(Ordering::SeqCst) == s0;
    // 正对照 2：源未换（重新放回 A 后重新生成计划与身份）→ 重试只得到 A 的画面
    put(&a, &s1)?;
    put(&a, &s2)?;
    let fresh = cur(serde_json::to_value(vec![guard_of("f", &s1), guard_of("g", &s2)]).unwrap());
    let q2_snap = JobSnapshot {
        id: "current-ok".into(),
        kind: "export".into(),
        lane: Lane::Export,
        state: State::Failed,
        progress: 0.0,
        request: fresh,
        request_key: None,
        result: None,
        error: None,
        retry_of: None,
        seq: 99,
        created_ms: 99,
        updated_ms: 99,
    };
    q.restore(vec![q2_snap]);
    let n = ui_retry("current-ok").map_err(|e| e.message)?;
    let r2 = wait(&n);
    let (luma_ok, lumas) = match r2.result.as_ref().and_then(|v| v["output"].as_str()).map(PathBuf::from) {
        Some(o) => {
            let l1 = luma_at(ctx, &o, None)?;
            let l2 = luma_at(ctx, &o, Some(0.1))?;
            let ok = l1 > 150.0 && l2 > 150.0;
            let _ = std::fs::remove_file(&o);
            (ok, format!("首帧 {l1:.0}、末帧 {l2:.0}"))
        }
        None => (false, format!("{:?}", r2.error.map(|e| e.code))),
    };
    rep.check(
        "T2.current_retry_control",
        swapped_ok && luma_ok,
        "当前格式任务：源被换时拒绝；源一致时重试只得到 A 画面",
        format!("换片后重试→{:?}；源一致重试→{lumas}（A≈200，B≈20）", r.error.map(|e| e.code)),
        ev,
    );
    let _ = all_blocked;
    q.shutdown(std::time::Duration::from_secs(5));
    for f in [&s1, &s2, &a, &b] {
        let _ = std::fs::remove_file(f);
    }
    Ok(())
}

fn gen_variant(ctx: &Ctx, spec: &Spec, post: &[&str], name: &str, pre_input: &[&str]) -> Result<PathBuf, String> {
    let raw = ctx.dir.join(format!("{name}-raw.mp4"));
    calib::generate(&ctx.tools.ffmpeg, spec, &raw)?;
    let out = ctx.dir.join(format!("{name}.mp4"));
    let mut c = Command::new(&ctx.tools.ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error", "-y"]).args(pre_input).arg("-i").arg(&raw).args(post).arg(&out);
    let st = c.status().map_err(|e| e.to_string())?;
    if !st.success() {
        return Err(format!("生成变体 {name} 失败"));
    }
    let _ = std::fs::remove_file(&raw);
    Ok(out)
}

fn single_project(ctx: &Ctx, path: &Path, id: &str, in_sec: Rational, out_sec: Rational, fit: Fit, fps: i64) -> Result<ProjectV1, String> {
    let pr = probe(&ctx.tools, path).map_err(|e| e.to_string())?;
    let m = pr.to_media_ref(id, &path.display().to_string());
    let mut p = ProjectV1::from_json(SAMPLE).unwrap();
    p.media = vec![m.clone()];
    p.timeline.truncate(1);
    p.timeline[0].media_id = id.into();
    p.timeline[0].fit = fit;
    p.timeline[0].in_pts = m.start_pts + in_sec.div(m.time_base).unwrap().round_half_up();
    p.timeline[0].out_pts = m.start_pts + out_sec.div(m.time_base).unwrap().round_half_up();
    p.output.fps = Rational::int(fps);
    p.validate().map_err(|e| e.to_string())?;
    Ok(p)
}

fn variants(ctx: &Ctx, rep: &mut Report) -> Result<(), String> {
    let ev = "media-cases.json";
    // 旋转 90°：存储 1280×720，显示 720×1280，等比放入 1280×720 → 内容 404×720
    let r = Spec { id: 'd', width: 1280, height: 720, fps: 60, seconds: 3, bg: (40, 40, 40), audio: true, gop: 60 };
    let rot = gen_variant(ctx, &r, &["-c", "copy"], "rot90", &["-display_rotation", "90"])?;
    let pr = probe(&ctx.tools, &rot).map_err(|e| e.to_string())?;
    let p = single_project(ctx, &rot, "d", Rational::ZERO, Rational::int(2), Fit::Contain, 60)?;
    let (plan, out) = export(ctx, &p, "旋转")?;
    let v = vm_media::verify::verify_output(&ctx.tools, &out, &plan)?;
    let l = plan.segments[0].layout;
    rep.check(
        "MED-01.rotation",
        pr.video.rotation != 0 && v.ok && !v.has_rotation && l.scale_w == 404 && l.scale_h == 720,
        "识别旋转、交换宽高后等比放入 404×720，成片无旋转元数据",
        format!("rotation={} layout {}×{} 成片问题 {:?}", pr.video.rotation, l.scale_w, l.scale_h, v.problems),
        ev,
    );

    // 非方形像素：1440×1080 SAR 4:3（已是 16:9 显示）→ 1280×720 不重复拉宽
    let n = Spec { id: 'e', width: 1440, height: 1080, fps: 60, seconds: 3, bg: (60, 30, 30), audio: true, gop: 60 };
    let nsq = gen_variant(ctx, &n, &["-c", "copy", "-bsf:v", "h264_metadata=sample_aspect_ratio=4/3"], "nonsquare", &[])?;
    let pr = probe(&ctx.tools, &nsq).map_err(|e| e.to_string())?;
    let p = single_project(ctx, &nsq, "e", Rational::ZERO, Rational::int(2), Fit::Stretch, 60)?;
    let (_plan, out) = export(ctx, &p, "非方形")?;
    let (w, h, frames) = decode_gray(&ctx.tools, &out)?;
    let (dx, dy) = calib::ring_diameters(&frames[20], w, h, (0, 0, w, h));
    // 源存储像素里是正圆，显示时 SAR 4:3 → 横纵比 4/3；成片应同样是 4/3，而不是 16/9
    rep.check(
        "MED-01.nonsquare_once",
        pr.video.sar == Rational::new(4, 3).unwrap() && ((dx / dy) - 4.0 / 3.0).abs() / (4.0 / 3.0) < 0.02,
        "SAR 4:3 只规范化一次：圆横纵比 1.333（不是 1.778）",
        format!("SAR {} 比 {:.3}", pr.video.sar, dx / dy),
        ev,
    );

    // R8：原始比例走 Rust 唯一画幅函数（canvas_for）——非方形像素按显示比例放入，不被当成 4:3/16:9 重算
    {
        let geo =
            vm_core::SourceGeometry { width: pr.video.width, height: pr.video.height, sar: pr.video.sar, rotation: pr.video.rotation };
        let cv = vm_core::canvas::canvas_for(&geo, vm_core::canvas::AspectPreset::Original, Some(1080));
        let mut p = single_project(ctx, &nsq, "e", Rational::ZERO, Rational::int(2), Fit::Contain, 60)?;
        p.output.width = cv.width;
        p.output.height = cv.height;
        let (plan, out) = export(ctx, &p, "非方形原始比例")?;
        let v = vm_media::verify::verify_output(&ctx.tools, &out, &plan)?;
        let (w, h, frames) = decode_gray(&ctx.tools, &out)?;
        let (dx, dy) = calib::ring_diameters(&frames[20], w, h, (0, 0, w, h));
        rep.check(
            "R8.original_nonsquare",
            cv.width == 1920 && cv.height == 1080 && v.ok && v.sar == "1:1" && ((dx / dy) - 4.0 / 3.0).abs() / (4.0 / 3.0) < 0.02,
            "1440×1080 SAR 4:3 原始比例 → 1920×1080 方形像素，圆横纵比 1.333",
            format!("画布 {}×{} SAR {} 比 {:.3} 问题 {:?}", cv.width, cv.height, v.sar, dx / dy, v.problems),
            ev,
        );
    }
    // R8：16:10 原始比例改高度（720）→ 1152×720；16:9 拉伸同高度 → 1280×720（不互相串）
    {
        let s10 = Spec { id: 'k', width: 1680, height: 1050, fps: 60, seconds: 3, bg: (30, 70, 40), audio: true, gop: 60 };
        let f10 = gen_variant(ctx, &s10, &["-c", "copy"], "w1610", &[])?;
        let pr10 = probe(&ctx.tools, &f10).map_err(|e| e.to_string())?;
        let geo = vm_core::SourceGeometry {
            width: pr10.video.width,
            height: pr10.video.height,
            sar: pr10.video.sar,
            rotation: pr10.video.rotation,
        };
        let co = vm_core::canvas::canvas_for(&geo, vm_core::canvas::AspectPreset::Original, Some(720));
        let cs = vm_core::canvas::canvas_for(&geo, vm_core::canvas::AspectPreset::Wide16x9, Some(720));
        let mut p = single_project(ctx, &f10, "k", Rational::ZERO, Rational::int(2), Fit::Contain, 30)?;
        p.output.width = co.width;
        p.output.height = co.height;
        let (plan, out) = export(ctx, &p, "16比10原始")?;
        let v = vm_media::verify::verify_output(&ctx.tools, &out, &plan)?;
        rep.check(
            "R8.original_16x10_resized",
            (co.width, co.height) == (1152, 720) && (cs.width, cs.height) == (1280, 720) && v.ok && v.width == 1152 && v.frames == 60,
            "16:10 原始比例 720p → 1152×720（30 fps 2 秒 60 帧）；16:9 拉伸 720p → 1280×720",
            format!(
                "原始 {}×{} 拉伸 {}×{} 成片 {}×{} {} 帧 标签 {} 问题 {:?}",
                co.width,
                co.height,
                cs.width,
                cs.height,
                v.width,
                v.height,
                v.frames,
                vm_core::canvas::aspect_label(geo.dar()),
                v.problems
            ),
            ev,
        );
    }

    // 晚起声 0.5 秒 + 早结束（音频比视频短 1 秒）
    let late = Spec { id: 'f', width: 960, height: 720, fps: 60, seconds: 4, bg: (20, 60, 100), audio: true, gop: 60 };
    let raw = ctx.dir.join("late-raw.mp4");
    calib::generate(&ctx.tools.ffmpeg, &late, &raw)?;
    let wav = ctx.dir.join("late.wav");
    calib::write_wav(&wav, 3).map_err(|e| e.to_string())?;
    let latef = ctx.dir.join("late.mp4");
    let st = Command::new(&ctx.tools.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&raw)
        .args(["-itsoffset", "0.5", "-i"])
        .arg(&wav)
        .args(["-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k"])
        .arg(&latef)
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        return Err("生成晚起声样片失败".into());
    }
    let pr = probe(&ctx.tools, &latef).map_err(|e| e.to_string())?;
    let p = single_project(ctx, &latef, "f", Rational::ZERO, Rational::int(4), Fit::Stretch, 60)?;
    let (plan, out) = export(ctx, &p, "晚起声")?;
    let pcm = decode_pcm(&ctx.tools, &out)?;
    let ons = onsets(&pcm);
    let n = pcm.len() / 2;
    // 源：视频每整秒闪光；音频脉冲在 0.5、1.5、2.5、3.5? 不——wav 每整秒脉冲 + 0.5 偏移 → 0.5,1.5,2.5（3 秒长）
    let want = [0.5, 1.5, 2.5];
    let ok = ons.len() == 3 && ons.iter().zip(want.iter()).all(|(a, b)| (a - b).abs() <= 0.04);
    rep.check(
        "MED-05.late_and_short_audio",
        ok && (n as i64 - plan.total_samples).abs() <= 2048,
        "晚起 0.5 秒保留偏移（脉冲 0.5/1.5/2.5 秒），早结束补尾静音，总长 4 秒",
        format!("偏移 {:?}，脉冲 {:?}，采样 {n}", pr.audio_offset_sec.map(|r| r.to_f64()), ons),
        ev,
    );

    // VFR + 120fps 长 GOP：已知帧号选点必须命中源帧
    let hspec = Spec { id: 'g', width: 960, height: 720, fps: 120, seconds: 4, bg: (90, 90, 20), audio: true, gop: 480 };
    let hfr = gen_variant(ctx, &hspec, &["-c", "copy"], "hfr120", &[])?;
    let vspec = Spec { id: 'h', width: 960, height: 720, fps: 60, seconds: 4, bg: (30, 30, 90), audio: true, gop: 120 };
    let vfr = gen_variant(
        ctx,
        &vspec,
        &[
            "-vf",
            "select='not(eq(mod(n\\,3)\\,2))'",
            "-fps_mode",
            "vfr",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "14",
            "-g",
            "120",
            "-c:a",
            "copy",
        ],
        "vfr",
        &[],
    )?;
    for (path, id, fps, label) in [(&hfr, "g", 120i64, "120fps 长 GOP"), (&vfr, "h", 60, "VFR")] {
        let pr = probe(&ctx.tools, path).map_err(|e| e.to_string())?;
        let idx = frame_index(&ctx.tools, path, pr.video.index, None).map_err(|e| e.to_string())?;
        let (w, h, frames) = decode_gray(&ctx.tools, path)?;
        let full = (0, 0, w, h);
        let mut bad = Vec::new();
        let picks: Vec<usize> = (0..10).map(|k| 13 + k * (idx.len() - 40) / 10).collect();
        for &i in &picks {
            let fr = idx.range(i).unwrap();
            let src_code = calib::read_code(&frames[i], w, full).map(|x| x.1);
            let mut p = single_project(ctx, path, id, Rational::ZERO, Rational::int(1), Fit::Stretch, fps)?;
            p.timeline[0].in_pts = idx.mark_in(fr.start_pts + 1);
            p.timeline[0].out_pts = idx.mark_out(idx.range(i + 5).unwrap().start_pts);
            let plan = RenderPlan::compile(&p).map_err(|e| e.to_string())?;
            let pcm_dir = ctx.out.join(format!("pick-{id}-{i}.y"));
            // 只渲染第一帧验证选点：直接用生产 filter 输出 1 帧灰度
            let mut c = ctx.tools.ffmpeg_cmd();
            c.args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(vm_media::compile::input_args(&plan))
                .arg("-filter_complex")
                .arg(vm_media::compile::filter_graph(&plan, false))
                .args(["-map", "[vout]", "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray"])
                .arg(&pcm_dir)
                .args(["-map", "[aout]", "-f", "null", "-"]);
            ctx.tools.run(c, "ffmpeg").map_err(|e| e.to_string())?;
            let g = std::fs::read(&pcm_dir).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&pcm_dir);
            let got = calib::read_code(&g, plan.width as usize, (0, 0, plan.width as usize, plan.height as usize)).map(|x| x.1);
            if got.is_none() || got != src_code {
                bad.push(format!("帧{i}: 源 {src_code:?} 导出首帧 {got:?}"));
            }
        }
        let _ = h;
        rep.check(
            &format!("MED-02.{id}"),
            bad.is_empty(),
            format!("{label}：10 个已知帧的 I 点导出首帧 = 源帧"),
            if bad.is_empty() { "10/10".into() } else { bad.join("；") },
            ev,
        );
    }
    Ok(())
}

fn failures(ctx: &Ctx, rep: &mut Report, p: &ProjectV1) -> Result<(), String> {
    let ev = "media-cases.json";
    let plan = RenderPlan::compile(p).map_err(|e| e.to_string())?;
    let snapshot = |d: &Path| -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = std::fs::read_dir(d)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.metadata().map(|m| m.len()).unwrap_or(0)))
            .collect();
        v.sort();
        v
    };
    let src_before = snapshot(&ctx.dir);
    let out_before = snapshot(&ctx.out);

    // 取消：编码开始后 1.5 秒取消
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        c2.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let req = ExportRequest {
        plan: &plan,
        encoder: ctx.encoder,
        out_dir: &ctx.out,
        base_name: "取消测试",
        job_id: "cancel1",
        free_space_override: None,
        guard: None,
    };
    let r = run_export(&ctx.tools, &req, cancel, |_, _| {});
    t.join().unwrap();
    let code = r.as_ref().err().map(|e| e.code.clone()).unwrap_or_default();
    rep.check(
        "MED-06.cancel",
        code == codes::CANCELLED && !temp_path(&ctx.out, "cancel1").exists() && snapshot(&ctx.out) == out_before,
        "CANCELLED，无临时文件，输出目录不变",
        format!("{code}，临时文件存在={}", temp_path(&ctx.out, "cancel1").exists()),
        ev,
    );

    // 盘满（可控故障：覆盖剩余空间读数）
    let req = ExportRequest {
        plan: &plan,
        encoder: ctx.encoder,
        out_dir: &ctx.out,
        base_name: "盘满",
        job_id: "full1",
        free_space_override: Some(1024),
        guard: None,
    };
    let r = run_export(&ctx.tools, &req, Arc::new(AtomicBool::new(false)), |_, _| {});
    let code = r.as_ref().err().map(|e| e.code.clone()).unwrap_or_default();
    rep.check("MED-06.disk_full", code == codes::DISK_FULL && snapshot(&ctx.out) == out_before, "DISK_FULL，未写任何文件", code, ev);

    // 缺源
    let mut miss = p.clone();
    miss.media[0].path = ctx.dir.join("不存在.mp4").display().to_string();
    let mplan = RenderPlan::compile(&miss).unwrap();
    let req = ExportRequest {
        plan: &mplan,
        encoder: ctx.encoder,
        out_dir: &ctx.out,
        base_name: "缺源",
        job_id: "miss1",
        free_space_override: None,
        guard: None,
    };
    let r = run_export(&ctx.tools, &req, Arc::new(AtomicBool::new(false)), |_, _| {});
    let e = r.err();
    rep.check(
        "MED-06.missing_source",
        e.as_ref().map(|e| e.code.as_str()) == Some(codes::SOURCE_OFFLINE)
            && e.as_ref().and_then(|e| e.entity_id.clone()).as_deref() == Some("seg-1"),
        "SOURCE_OFFLINE 并指明片段 seg-1",
        format!("{:?}", e.map(|e| (e.code, e.entity_id))),
        ev,
    );

    // 编码器失败：选一个本机探测不可用的编码器
    let rep_enc = probe_encoders(&ctx.tools, &ctx.out);
    if let Some(bad) = rep_enc.results.iter().find(|r| !r.available).map(|r| r.encoder) {
        let req = ExportRequest {
            plan: &plan,
            encoder: bad,
            out_dir: &ctx.out,
            base_name: "坏编码器",
            job_id: "enc1",
            free_space_override: None,
            guard: None,
        };
        let r = run_export(&ctx.tools, &req, Arc::new(AtomicBool::new(false)), |_, _| {});
        let e = r.err();
        rep.check(
            "MED-06.encoder_failure",
            e.as_ref().map_or(false, |e| e.retryable && (e.code == codes::NO_ENCODER || e.code == codes::IO))
                && !temp_path(&ctx.out, "enc1").exists()
                && snapshot(&ctx.out) == out_before,
            "编码器失败可重试，无残留",
            format!("{:?} via {}", e.map(|e| e.code), bad.ffmpeg_name()),
            ev,
        );
    } else {
        rep.blocked("MED-06.encoder_failure", "本机所有编码器都可用，无法构造失败");
    }

    // 同名：先导出一次，再导出同名，原目标不变
    let mut short = p.clone();
    short.timeline.truncate(1);
    let (_, first) = export(ctx, &short, "同名")?;
    let before = std::fs::metadata(&first).unwrap().len();
    let (_, second) = export(ctx, &short, "同名")?;
    rep.check(
        "MED-06.name_conflict",
        first != second
            && std::fs::metadata(&first).unwrap().len() == before
            && second.file_name().unwrap().to_string_lossy().contains("(2)"),
        "第二次自动编号「同名 (2).mp4」，原文件不变",
        second.file_name().unwrap().to_string_lossy().into_owned(),
        ev,
    );
    rep.check("MED-06.sources_untouched", snapshot(&ctx.dir) == src_before, "原片目录内容不变", "一致", ev);
    // 编码器能力记录
    let summary: Vec<String> = rep_enc
        .results
        .iter()
        .map(|r| format!("{}={}", r.encoder.ffmpeg_name(), if r.available && r.decoded_ok { "可用" } else { "不可用" }))
        .collect();
    rep.check(
        "VM-22.encoder_probe_ran",
        rep_enc.results.iter().any(|r| r.available && r.decoded_ok),
        "至少一个编码器试编码并解码通过",
        summary.join(" "),
        ev,
    );
    Ok(())
}
