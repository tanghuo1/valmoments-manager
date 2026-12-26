//! ffprobe 探测：流索引、时间基、首个显示时间、时长、旋转、SAR、帧率、音轨。
//! 区分探测失败、文件写入中与解码不支持。

use crate::tools::{MediaTools, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use vm_core::frame::FrameIndex;
use vm_core::project::MediaRef;
use vm_core::Rational;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoInfo {
    pub index: u32,
    pub codec: String,
    pub profile: String,
    pub width: u32,
    pub height: u32,
    pub sar: Rational,
    pub rotation: i32,
    pub time_base: Rational,
    pub start_pts: i64,
    pub duration_pts: i64,
    pub avg_fps: Rational,
    pub r_fps: Rational,
    pub pix_fmt: String,
    pub color_transfer: String,
    pub nb_frames: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioInfo {
    pub index: u32,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub time_base: Rational,
    pub start_pts: i64,
    pub duration_pts: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Probe {
    pub container: String,
    pub duration_sec: Option<Rational>,
    pub size: u64,
    pub video: VideoInfo,
    pub audio: Option<AudioInfo>,
    /// 首个音频采样相对首个视频帧的偏移（秒），正数 = 晚起。
    pub audio_offset_sec: Option<Rational>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("文件不存在或无法读取")]
    NotFound,
    #[error("文件可能仍在写入（录制中）")]
    Growing,
    #[error("没有可用的视频轨")]
    NoVideo,
    #[error("不支持的视频编码 {0}")]
    Unsupported(String),
    #[error("探测失败：{0}")]
    Tool(#[from] ToolError),
    #[error("探测结果无法解析：{0}")]
    Parse(String),
}

impl ProbeError {
    pub fn code(&self) -> &'static str {
        match self {
            ProbeError::NotFound => vm_core::codes::SOURCE_OFFLINE,
            ProbeError::Unsupported(_) | ProbeError::NoVideo => vm_core::codes::UNSUPPORTED_STREAM,
            _ => vm_core::codes::IO,
        }
    }
}

fn rat(v: &Value) -> Option<Rational> {
    let s = v.as_str()?;
    let (a, b) = s.split_once(['/', ':'])?;
    let (a, b) = (a.trim().parse::<i64>().ok()?, b.trim().parse::<i64>().ok()?);
    if b == 0 || a == 0 {
        return None;
    }
    Rational::new(a, b).ok()
}
fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}

pub const SUPPORTED_VIDEO: &[&str] = &["h264", "hevc", "mpeg4", "vp9", "av1"];

pub fn probe(tools: &MediaTools, path: &Path) -> Result<Probe, ProbeError> {
    let meta = std::fs::metadata(path).map_err(|_| ProbeError::NotFound)?;
    let mut c = tools.ffprobe_cmd();
    c.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).arg(path);
    let out = tools.run(c, "ffprobe").map_err(|e| {
        // 写入中的 mp4 通常缺 moov
        if let ToolError::Failed { stderr, .. } = &e {
            if stderr.contains("moov atom not found") {
                return ProbeError::Growing;
            }
        }
        ProbeError::Tool(e)
    })?;
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| ProbeError::Parse(e.to_string()))?;
    parse_probe(&v, meta.len())
}

pub fn parse_probe(v: &Value, size: u64) -> Result<Probe, ProbeError> {
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let is_cover = |s: &Value| s["disposition"]["attached_pic"].as_i64() == Some(1);
    let vids: Vec<&Value> = streams.iter().filter(|s| s["codec_type"] == "video" && !is_cover(s)).collect();
    let vs = vids
        .iter()
        .find(|s| s["disposition"]["default"].as_i64() == Some(1))
        .or(vids.first())
        .copied()
        .ok_or(ProbeError::NoVideo)?;
    let codec = vs["codec_name"].as_str().unwrap_or("").to_string();
    if !SUPPORTED_VIDEO.contains(&codec.as_str()) {
        return Err(ProbeError::Unsupported(codec));
    }
    let tb = rat(&vs["time_base"]).ok_or_else(|| ProbeError::Parse("time_base".into()))?;
    let mut rotation = 0;
    if let Some(sd) = vs["side_data_list"].as_array() {
        for d in sd {
            if let Some(r) = d["rotation"].as_i64().or_else(|| d["rotation"].as_f64().map(|f| f as i64)) {
                rotation = (-(r as i32)).rem_euclid(360);
            }
        }
    }
    if let Some(r) = vs["tags"]["rotate"].as_str().and_then(|s| s.parse::<i32>().ok()) {
        rotation = r.rem_euclid(360);
    }
    let start_pts = int(&vs["start_pts"]).unwrap_or(0);
    let fmt_dur = v["format"]["duration"].as_str().and_then(|s| s.parse::<f64>().ok());
    let duration_pts = int(&vs["duration_ts"])
        .or_else(|| {
            let d = vs["duration"].as_str()?.parse::<f64>().ok().or(fmt_dur)?;
            Some((d * tb.den as f64 / tb.num as f64).round() as i64)
        })
        .unwrap_or(0);
    let video = VideoInfo {
        index: vs["index"].as_u64().unwrap_or(0) as u32,
        codec,
        profile: vs["profile"].as_str().unwrap_or("").into(),
        width: vs["width"].as_u64().unwrap_or(0) as u32,
        height: vs["height"].as_u64().unwrap_or(0) as u32,
        sar: rat(&vs["sample_aspect_ratio"]).unwrap_or(Rational::ONE),
        rotation,
        time_base: tb,
        start_pts,
        duration_pts,
        avg_fps: rat(&vs["avg_frame_rate"]).unwrap_or(Rational::ZERO),
        r_fps: rat(&vs["r_frame_rate"]).unwrap_or(Rational::ZERO),
        pix_fmt: vs["pix_fmt"].as_str().unwrap_or("").into(),
        color_transfer: vs["color_transfer"].as_str().unwrap_or("").into(),
        nb_frames: int(&vs["nb_frames"]),
    };
    let auds: Vec<&Value> = streams.iter().filter(|s| s["codec_type"] == "audio").collect();
    let audio = auds
        .iter()
        .find(|s| s["disposition"]["default"].as_i64() == Some(1))
        .or(auds.first())
        .and_then(|a| {
            Some(AudioInfo {
                index: a["index"].as_u64()? as u32,
                codec: a["codec_name"].as_str().unwrap_or("").into(),
                sample_rate: a["sample_rate"].as_str()?.parse().ok()?,
                channels: a["channels"].as_u64().unwrap_or(2) as u32,
                time_base: rat(&a["time_base"])?,
                start_pts: int(&a["start_pts"]).unwrap_or(0),
                duration_pts: int(&a["duration_ts"]),
            })
        });
    let audio_offset_sec = audio.as_ref().and_then(|a| {
        let av = a.time_base.mul_int(a.start_pts).ok()?;
        let vv = tb.mul_int(start_pts).ok()?;
        av.sub(vv).ok()
    });
    Ok(Probe {
        container: v["format"]["format_name"].as_str().unwrap_or("").into(),
        duration_sec: fmt_dur.map(|d| Rational::new((d * 1000.0).round() as i64, 1000).unwrap_or(Rational::ZERO)),
        size,
        video,
        audio,
        audio_offset_sec,
    })
}

impl Probe {
    pub fn fps(&self) -> Rational {
        if self.video.avg_fps.num > 0 {
            self.video.avg_fps
        } else {
            self.video.r_fps
        }
    }
    /// 平均帧率与标称帧率不一致视为可变帧率。
    pub fn is_vfr(&self) -> bool {
        self.video.avg_fps.num > 0 && self.video.r_fps.num > 0 && self.video.avg_fps != self.video.r_fps
    }
    pub fn to_media_ref(&self, id: &str, path: &str) -> MediaRef {
        MediaRef {
            id: id.into(),
            path: path.into(),
            clip_id: None,
            media_version: None,
            width: self.video.width,
            height: self.video.height,
            sar: self.video.sar,
            rotation: self.video.rotation,
            time_base: self.video.time_base,
            start_pts: self.video.start_pts,
            duration_pts: self.video.duration_pts,
            fps: self.fps(),
            video_stream: self.video.index,
            audio_stream: self.audio.as_ref().map(|a| a.index),
            extra: Default::default(),
        }
    }
}

/// 读取视频轨帧 PTS 表（不解码，读包）。`window` 为 (起, 止) 秒，None 读全片。
pub fn frame_index(tools: &MediaTools, path: &Path, stream: u32, window: Option<(f64, f64)>) -> Result<FrameIndex, ProbeError> {
    let mut c = tools.ffprobe_cmd();
    c.args(["-v", "error", "-select_streams"]).arg(stream.to_string());
    if let Some((a, b)) = window {
        c.arg("-read_intervals").arg(format!("{:.3}%{:.3}", a.max(0.0), b));
    }
    c.args(["-show_entries", "packet=pts,duration", "-of", "csv=p=0"]).arg(path);
    let out = tools.run(c, "ffprobe")?;
    let mut pts = Vec::new();
    let mut last_end = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut it = line.split(',');
        if let Some(Ok(p)) = it.next().map(|s| s.trim().parse::<i64>()) {
            pts.push(p);
            if let Some(Ok(d)) = it.next().map(|s| s.trim().parse::<i64>()) {
                let e = p + d;
                last_end = Some(last_end.map_or(e, |x: i64| x.max(e)));
            }
        }
    }
    FrameIndex::new(pts, last_end).ok_or_else(|| ProbeError::Parse("没有视频帧".into()))
}
