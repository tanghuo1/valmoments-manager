//! OutputVerifier：成片探测流、画幅、SAR、帧数、音视频时长与轨道，再解码首尾及每个接缝前后确认。
//! 日常导出只解码首尾与接缝附近的短窗口；完整逐帧来源校验放在集成测试（vmtest Media 组）。

use crate::tools::MediaTools;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use vm_core::RenderPlan;

#[derive(Debug, Clone, Serialize, Default)]
pub struct VerifyReport {
    pub ok: bool,
    pub width: u32,
    pub height: u32,
    pub sar: String,
    pub dar: String,
    pub video_codec: String,
    pub pix_fmt: String,
    pub frames: i64,
    pub audio_codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub duration_sec: f64,
    pub has_rotation: bool,
    /// 编码器没有写出像素比例（ffprobe 报 0:1 / N/A）。单列，不当作 1:1。
    pub sar_unknown: bool,
    pub video_duration_sec: f64,
    pub audio_duration_sec: f64,
    /// 解码检查过的时间点（秒）：首、尾、每个接缝前后
    pub decoded_at: Vec<f64>,
    pub problems: Vec<String>,
}

pub fn verify_output(tools: &MediaTools, path: &Path, plan: &RenderPlan) -> Result<VerifyReport, String> {
    let mut c = tools.ffprobe_cmd();
    c.args(["-v", "error", "-count_packets", "-print_format", "json", "-show_streams", "-show_format"]).arg(path);
    let out = tools.run(c, "ffprobe").map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let mut r = VerifyReport::default();
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let vs = streams.iter().find(|s| s["codec_type"] == "video");
    let as_ = streams.iter().find(|s| s["codec_type"] == "audio");
    match vs {
        Some(s) => {
            r.width = s["width"].as_u64().unwrap_or(0) as u32;
            r.height = s["height"].as_u64().unwrap_or(0) as u32;
            r.sar = s["sample_aspect_ratio"].as_str().unwrap_or("1:1").into();
            r.dar = s["display_aspect_ratio"].as_str().unwrap_or("").into();
            r.video_codec = s["codec_name"].as_str().unwrap_or("").into();
            r.pix_fmt = s["pix_fmt"].as_str().unwrap_or("").into();
            r.frames = s["nb_read_packets"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0);
            r.video_duration_sec = s["duration"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0.0);
            r.has_rotation =
                s["side_data_list"].as_array().map_or(false, |l| l.iter().any(|d| d["rotation"].as_i64().map_or(false, |x| x != 0)));
        }
        None => r.problems.push("没有视频轨".into()),
    }
    match as_ {
        Some(s) => {
            r.audio_codec = s["codec_name"].as_str().unwrap_or("").into();
            r.sample_rate = s["sample_rate"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0);
            r.channels = s["channels"].as_u64().unwrap_or(0) as u32;
            r.audio_duration_sec = s["duration"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0.0);
        }
        None => r.problems.push("没有音频轨".into()),
    }
    r.duration_sec = v["format"]["duration"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0.0);
    if (r.width, r.height) != (plan.width, plan.height) {
        r.problems.push(format!("尺寸 {}×{} ≠ {}×{}", r.width, r.height, plan.width, plan.height));
    }
    if r.sar == "0:1" || r.sar == "N/A" || r.sar.is_empty() {
        r.sar_unknown = true; // 单列报告；测试中要求实测为 1:1
    } else if r.sar != "1:1" {
        r.problems.push(format!("SAR {} 不是方形像素", r.sar));
    }
    // 宽高比按尺寸核对（DAR = 宽:高，方形像素）
    if let Some((a, b)) = r.dar.split_once(':').and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?))) {
        if a > 0 && b > 0 && a * r.height as u64 != b * r.width as u64 {
            r.problems.push(format!("DAR {} 与尺寸 {}×{} 不符", r.dar, r.width, r.height));
        }
    }
    if r.video_codec != "h264" {
        r.problems.push(format!("视频编码 {}", r.video_codec));
    }
    if r.pix_fmt != "yuv420p" && r.pix_fmt != "nv12" {
        r.problems.push(format!("像素格式 {}", r.pix_fmt));
    }
    if r.frames != plan.total_frames {
        r.problems.push(format!("帧数 {} ≠ 计划 {}", r.frames, plan.total_frames));
    }
    if r.audio_codec != "aac" || r.sample_rate != plan.sample_rate || r.channels != plan.channels {
        r.problems.push(format!("音频 {} {}Hz {}ch", r.audio_codec, r.sample_rate, r.channels));
    }
    if r.has_rotation {
        r.problems.push("成片仍带旋转元数据".into());
    }
    // 音视频时长：都应等于计划总长（容差：1 个视频帧 + 1 个 AAC 帧 + 封装填充）
    let total = plan.total_duration.to_f64();
    let fd = plan.fps.recip().map(|x| x.to_f64()).unwrap_or(1.0 / 60.0);
    let tol = fd + 1024.0 / plan.sample_rate.max(1) as f64 + 0.03;
    if r.video_duration_sec > 0.0 && (r.video_duration_sec - total).abs() > tol {
        r.problems.push(format!("视频时长 {:.3}s ≠ 计划 {:.3}s", r.video_duration_sec, total));
    }
    if r.audio_duration_sec > 0.0 && (r.audio_duration_sec - total).abs() > tol {
        r.problems.push(format!("音频时长 {:.3}s ≠ 计划 {:.3}s", r.audio_duration_sec, total));
    }
    // 解码首尾，以及每个接缝前后（各 0.25 秒窗口）确认可读、无中段损坏
    let mut points = vec![0.0, (total - 0.5).max(0.0)];
    for s in plan.segments.iter().skip(1) {
        let t = s.first_frame as f64 * fd;
        points.push((t - 0.25).max(0.0));
    }
    points.sort_by(|a, b| a.partial_cmp(b).unwrap());
    points.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    for ss in points {
        let mut d = tools.ffmpeg_cmd();
        d.args(["-hide_banner", "-v", "error", "-xerror", "-ss", &format!("{ss:.3}"), "-t", "0.5", "-i"])
            .arg(path)
            .args(["-f", "null", "-"]);
        match tools.run(d, "ffmpeg") {
            Ok(o) if !String::from_utf8_lossy(&o.stderr).trim().is_empty() => {
                r.problems.push(format!("解码 {ss:.2}s 附近有错误：{}", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("")))
            }
            Ok(_) => {}
            Err(e) => {
                let msg = e.to_string();
                let line = msg.lines().find(|l| l.contains("Invalid") || l.contains("error")).unwrap_or(msg.lines().next().unwrap_or(""));
                r.problems.push(format!("解码 {ss:.2}s 失败：{}", line.chars().take(160).collect::<String>()))
            }
        }
        r.decoded_at.push((ss * 1000.0).round() / 1000.0);
    }
    r.ok = r.problems.is_empty();
    Ok(r)
}
