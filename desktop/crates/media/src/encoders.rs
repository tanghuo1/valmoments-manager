//! EncoderProbe：逐项试编码并解码确认（NVENC / AMF / QSV / MF / 软件 x264），按工具版本缓存。

use crate::tools::MediaTools;
use serde::{Deserialize, Serialize};
use std::path::Path;
use vm_core::Rational;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Encoder {
    Nvenc,
    Amf,
    Qsv,
    Mf,
    X264,
}

pub const ALL: [Encoder; 5] = [Encoder::Nvenc, Encoder::Amf, Encoder::Qsv, Encoder::Mf, Encoder::X264];

impl Encoder {
    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            Encoder::Nvenc => "h264_nvenc",
            Encoder::Amf => "h264_amf",
            Encoder::Qsv => "h264_qsv",
            Encoder::Mf => "h264_mf",
            Encoder::X264 => "libx264",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Encoder::Nvenc => "NVIDIA 显卡（NVENC）",
            Encoder::Amf => "AMD 显卡（AMF）",
            Encoder::Qsv => "Intel 核显（QSV）",
            Encoder::Mf => "Windows 媒体基础（MF）",
            Encoder::X264 => "CPU 软件编码（x264）",
        }
    }
    pub fn is_hardware(self) -> bool {
        self != Encoder::X264
    }
    pub fn wants_nv12(self) -> bool {
        matches!(self, Encoder::Mf | Encoder::Qsv | Encoder::Amf)
    }
    /// 同画质目标的编码参数。
    pub fn args(self, w: u32, h: u32, fps: Rational) -> Vec<String> {
        let px = w as f64 * h as f64 * fps.to_f64().max(1.0);
        // 约 0.12 bit/像素/帧 的高质量上限，1080p60 ≈ 15 Mbps
        let kbps = ((px * 0.12) / 1000.0).clamp(2500.0, 60000.0) as u64;
        let b = format!("{kbps}k");
        let maxr = format!("{}k", kbps * 3 / 2);
        let gop = (fps.to_f64() * 2.0).round().max(1.0) as u64;
        let mut a: Vec<String> = vec!["-c:v".into(), self.ffmpeg_name().into()];
        let extra: Vec<String> = match self {
            Encoder::X264 => vec!["-preset", "veryfast", "-crf", "18", "-maxrate", &maxr, "-bufsize", &maxr, "-pix_fmt", "yuv420p"]
                .into_iter()
                .map(String::from)
                .collect(),
            Encoder::Nvenc => vec!["-preset", "p5", "-rc", "vbr", "-cq", "19", "-b:v", &b, "-maxrate", &maxr, "-pix_fmt", "yuv420p"]
                .into_iter()
                .map(String::from)
                .collect(),
            Encoder::Amf => {
                vec!["-quality", "balanced", "-rc", "vbr_peak", "-b:v", &b, "-maxrate", &maxr].into_iter().map(String::from).collect()
            }
            Encoder::Qsv => vec!["-preset", "medium", "-b:v", &b, "-maxrate", &maxr].into_iter().map(String::from).collect(),
            Encoder::Mf => vec!["-rate_control", "u_vbr", "-b:v", &b, "-hw_encoding", "true"].into_iter().map(String::from).collect(),
        };
        a.extend(extra);
        a.extend(["-g".into(), gop.to_string(), "-profile:v".into(), "high".into()]);
        if self == Encoder::Mf {
            // MF 不认 -profile:v high 字符串
            let n = a.len();
            a.truncate(n - 2);
        }
        a
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncoderStatus {
    pub encoder: Encoder,
    pub available: bool,
    pub decoded_ok: bool,
    pub millis: u64,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncoderReport {
    pub tool_version: String,
    pub results: Vec<EncoderStatus>,
}

impl EncoderReport {
    pub fn best(&self, prefer_hw: bool) -> Option<Encoder> {
        let ok = |e: &&EncoderStatus| e.available && e.decoded_ok;
        if prefer_hw {
            if let Some(e) = self.results.iter().filter(ok).find(|e| e.encoder.is_hardware()) {
                return Some(e.encoder);
            }
        }
        self.results.iter().find(|e| ok(e) && !e.encoder.is_hardware()).or(self.results.iter().find(ok)).map(|e| e.encoder)
    }
}

/// 用 testsrc 生成 1 秒 640×360 试编码，再完整解码确认。
pub fn probe_encoders(tools: &MediaTools, work: &Path) -> EncoderReport {
    let mut results = Vec::new();
    for e in ALL {
        let out = work.join(format!("enc-test-{}.mp4", e.ffmpeg_name()));
        let _ = std::fs::remove_file(&out);
        let t0 = std::time::Instant::now();
        let mut c = tools.ffmpeg_cmd();
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-filter_complex"])
            .arg(format!("testsrc2=size=640x360:rate=30:duration=1,format={}", if e.wants_nv12() { "nv12" } else { "yuv420p" }))
            .args(e.args(640, 360, Rational::int(30)))
            .arg(&out);
        let r = tools.run(c, "ffmpeg");
        let mut st = EncoderStatus { encoder: e, available: false, decoded_ok: false, millis: 0, error: String::new() };
        match r {
            Ok(_) => {
                st.available = true;
                let mut d = tools.ffmpeg_cmd();
                d.args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&out).args(["-f", "null", "-"]);
                match tools.run(d, "ffmpeg") {
                    Ok(_) => st.decoded_ok = out.metadata().map(|m| m.len() > 1000).unwrap_or(false),
                    Err(e) => st.error = format!("解码确认失败：{e}"),
                }
            }
            Err(err) => st.error = err.to_string().chars().take(300).collect(),
        }
        st.millis = t0.elapsed().as_millis() as u64;
        let _ = std::fs::remove_file(&out);
        results.push(st);
    }
    EncoderReport { tool_version: tools.version(), results }
}
