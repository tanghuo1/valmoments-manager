//! 不可变渲染计划。预览、接缝检查和正式导出都用它，保证区间、画幅、声音规则一致。
//!
//! 帧/采样分配：设累计精确时长 T_k，目标帧率 F，第 k 段结束时的累计帧数 = round(T_k × F)
//! （半数向上），每段帧数 = 相邻累计值之差；音频按 48000 同理。禁止逐段取整后累加。

use crate::canvas::{layout, Layout};
use crate::project::{ProjectError, ProjectV1};
use crate::rational::Rational;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanSegment {
    pub segment_id: String,
    pub media_id: String,
    pub path: String,
    pub video_stream: u32,
    pub audio_stream: Option<u32>,
    /// 源文件绝对时间（秒），含入点。
    pub in_sec: Rational,
    /// 排除出点。
    pub out_sec: Rational,
    pub duration: Rational,
    pub source_fps: Rational,
    pub layout: Layout,
    /// 输出时间线上的起始帧号（从 0 计）。
    pub first_frame: i64,
    pub frames: i64,
    pub first_sample: i64,
    pub samples: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderPlan {
    pub project_id: String,
    pub width: u32,
    pub height: u32,
    pub fps: Rational,
    pub sample_rate: u32,
    pub channels: u32,
    pub codec: String,
    pub pixel_format: String,
    pub container: String,
    pub total_duration: Rational,
    pub total_frames: i64,
    pub total_samples: i64,
    pub segments: Vec<PlanSegment>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error("工程没有片段")]
    Empty,
    #[error("片段 {0} 分配到 0 帧（太短）")]
    ZeroFrames(String),
    #[error("片段 {0} 画幅无效：{1}")]
    Canvas(String, String),
    #[error("片段 {0} 含基础版不支持的效果 {1}，请安装插件或另存无效果副本")]
    UnsupportedEffect(String, String),
    #[error("时间换算溢出")]
    Overflow,
}

impl From<crate::rational::RationalError> for PlanError {
    fn from(_: crate::rational::RationalError) -> Self {
        PlanError::Overflow
    }
}

impl RenderPlan {
    pub fn compile(p: &ProjectV1) -> Result<Self, PlanError> {
        p.validate()?;
        if p.timeline.is_empty() {
            return Err(PlanError::Empty);
        }
        let canvas = p.output.canvas().map_err(|e| PlanError::Canvas("output".into(), e.to_string()))?;
        let fps = p.output.fps;
        let sr = p.output.audio.sample_rate as i64;
        let mut cum = Rational::ZERO;
        let (mut prev_f, mut prev_s) = (0i64, 0i64);
        let mut segs = Vec::new();
        let mut warnings = Vec::new();
        for s in &p.timeline {
            for e in &s.effects {
                if e.enabled != Some(false) && !crate::ext::BUILTIN_EFFECTS.contains(&e.kind.as_str()) {
                    return Err(PlanError::UnsupportedEffect(s.id.clone(), e.kind.clone()));
                }
            }
            let m = p.media(&s.media_id).ok_or_else(|| ProjectError::MissingMedia(s.id.clone(), s.media_id.clone()))?;
            let d = p.segment_duration(s)?;
            cum = cum.add(d)?;
            let f_end = cum.mul(fps)?.round_half_up();
            let s_end = cum.mul_int(sr)?.round_half_up();
            let frames = f_end - prev_f;
            if frames <= 0 {
                return Err(PlanError::ZeroFrames(s.id.clone()));
            }
            let lay = layout(&m.geometry(), canvas, s.fit).map_err(|e| PlanError::Canvas(s.id.clone(), e.to_string()))?;
            if lay.upscaled {
                warnings.push(format!("片段 {} 会被放大到 {}×{}", s.id, canvas.width, canvas.height));
            }
            if m.fps.num > 0 && m.fps < fps {
                warnings.push(format!("片段 {} 源帧率低于输出帧率，会重复帧", s.id));
            }
            segs.push(PlanSegment {
                segment_id: s.id.clone(),
                media_id: m.id.clone(),
                path: m.path.clone(),
                video_stream: m.video_stream,
                audio_stream: m.audio_stream,
                in_sec: m.pts_to_sec(s.in_pts)?,
                out_sec: m.pts_to_sec(s.out_pts)?,
                duration: d,
                source_fps: m.fps,
                layout: lay,
                first_frame: prev_f,
                frames,
                first_sample: prev_s,
                samples: s_end - prev_s,
            });
            prev_f = f_end;
            prev_s = s_end;
        }
        Ok(RenderPlan {
            project_id: p.id.clone(),
            width: canvas.width,
            height: canvas.height,
            fps,
            sample_rate: p.output.audio.sample_rate,
            channels: p.output.audio.channels,
            codec: p.output.codec.clone(),
            pixel_format: p.output.pixel_format.clone(),
            container: p.output.container.clone(),
            total_duration: cum,
            total_frames: prev_f,
            total_samples: prev_s,
            segments: segs,
            warnings,
        })
    }

    pub fn first_frame_indices(&self) -> Vec<i64> {
        self.segments.iter().map(|s| s.first_frame).collect()
    }

    /// 需要补静音的采样帧数（无音轨片段）。
    pub fn silence_samples(&self) -> i64 {
        self.segments.iter().filter(|s| s.audio_stream.is_none()).map(|s| s.samples).sum()
    }

    /// 稳定指纹：工程修改后旧计划必须重算。
    pub fn fingerprint(&self) -> String {
        let s = serde_json::to_string(self).unwrap_or_default();
        // FNV-1a 64，避免额外依赖
        let mut h: u64 = 0xcbf29ce484222325;
        for b in s.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{h:016x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");
    const EXPECTED: &str = include_str!("../../../tests/fixtures/valmoments/expected.json");

    #[test]
    fn manual_sample_matches_expected() {
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        let plan = RenderPlan::compile(&p).unwrap();
        let e: serde_json::Value = serde_json::from_str(EXPECTED).unwrap();
        assert_eq!(plan.total_frames, e["manual"]["frame_count"].as_i64().unwrap());
        assert_eq!(plan.total_samples, e["manual"]["audio_frames_before_encoding"].as_i64().unwrap());
        assert_eq!(plan.silence_samples(), e["manual"]["silence_frames_before_encoding"].as_i64().unwrap());
        let want: Vec<i64> = e["manual"]["first_frame_indices"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
        assert_eq!(plan.first_frame_indices(), want);
        assert_eq!(plan.segments[0].in_sec, Rational::int(8));
        assert_eq!(plan.segments[0].layout.scale_w, 1280);
        assert_eq!(plan.segments[2].layout.pad_x, 0); // 1920x1080 contain → 满屏
    }

    #[test]
    fn variant_7_15_is_29s() {
        // 05-B6：第二段由 [6,15) 改为 [7,15)
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.timeline[1].in_pts = 7 * 60000;
        let plan = RenderPlan::compile(&p).unwrap();
        assert_eq!(plan.total_duration, Rational::int(29));
        assert_eq!(plan.total_frames, 1740);
        assert_eq!(plan.first_frame_indices(), vec![0, 600, 1080]);
        // C 移到最前：开场 11 秒无声
        let c = p.timeline.remove(2);
        p.timeline.insert(0, c);
        let plan = RenderPlan::compile(&p).unwrap();
        assert_eq!(plan.segments[0].audio_stream, None);
        assert_eq!(plan.segments[0].samples, 11 * 48000);
    }

    #[test]
    fn cumulative_rounding_not_per_segment() {
        // 三段各 1/3 秒 @ 50fps：逐段取整得 17+17+17=51，累计取整得 17+16+17=50
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.output.fps = Rational::int(50);
        for (i, s) in p.timeline.iter_mut().enumerate() {
            let tb = p.media.iter().find(|m| m.id == s.media_id).unwrap().time_base;
            let third = Rational::new(1, 3).unwrap().div(tb).unwrap().floor();
            s.in_pts = (i as i64 + 1) * 90000 * 0 + s.in_pts;
            s.out_pts = s.in_pts + third;
        }
        let plan = RenderPlan::compile(&p).unwrap();
        assert_eq!(plan.total_frames, 50);
        assert_eq!(plan.segments.iter().map(|s| s.frames).collect::<Vec<_>>(), vec![17, 16, 17]);
    }
}
