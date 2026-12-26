//! OutputVerifier：成片探测流、画幅、帧数与音频，再解码首尾确认。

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
            r.has_rotation = s["side_data_list"].as_array().map_or(false, |l| {
                l.iter().any(|d| d["rotation"].as_i64().map_or(false, |x| x != 0))
            });
        }
        None => r.problems.push("没有视频轨".into()),
    }
    match as_ {
        Some(s) => {
            r.audio_codec = s["codec_name"].as_str().unwrap_or("").into();
            r.sample_rate = s["sample_rate"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0);
            r.channels = s["channels"].as_u64().unwrap_or(0) as u32;
        }
        None => r.problems.push("没有音频轨".into()),
    }
    r.duration_sec = v["format"]["duration"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0.0);
    if (r.width, r.height) != (plan.width, plan.height) {
        r.problems.push(format!("尺寸 {}×{} ≠ {}×{}", r.width, r.height, plan.width, plan.height));
    }
    if !(r.sar == "1:1" || r.sar == "0:1" || r.sar == "N/A") {
        r.problems.push(format!("SAR {} 不是方形像素", r.sar));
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
    // 解码首尾各 1 秒确认可读
    for ss in [0.0, (plan.total_duration.to_f64() - 1.0).max(0.0)] {
        let mut d = tools.ffmpeg_cmd();
        d.args(["-hide_banner", "-loglevel", "error", "-ss", &format!("{ss:.3}"), "-t", "1", "-i"])
            .arg(path)
            .args(["-f", "null", "-"]);
        if let Err(e) = tools.run(d, "ffmpeg") {
            r.problems.push(format!("解码 {ss:.1}s 失败：{e}"));
        }
    }
    r.ok = r.problems.is_empty();
    Ok(r)
}
