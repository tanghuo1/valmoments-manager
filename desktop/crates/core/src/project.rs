//! 工程格式 v1（契约：tests/fixtures/valmoments/three-clips.vmproj.json）。
//! 区间按源视频轨绝对 PTS 存储：含入点、排除出点。未知字段原样保留。

use crate::canvas::{Canvas, Fit, SourceGeometry};
use crate::ext::EffectSpec;
use crate::rational::Rational;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub const PROJECT_VERSION: u32 = 1;
/// JS Number 能精确表示的最大整数。
pub const JS_SAFE_MAX: i64 = 9_007_199_254_740_991;

/// 时间戳：JSON 里小于 JS 安全整数时写数字，否则写十进制字符串；读取两种都接受。
pub mod pts_serde {
    use super::*;
    pub fn serialize<S: Serializer>(v: &i64, s: S) -> Result<S::Ok, S::Error> {
        if v.abs() <= JS_SAFE_MAX {
            s.serialize_i64(*v)
        } else {
            s.serialize_str(&v.to_string())
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        let v = Value::deserialize(d)?;
        match v {
            Value::Number(n) => n.as_i64().ok_or_else(|| serde::de::Error::custom("时间戳不是整数")),
            Value::String(s) => s.trim().parse::<i64>().map_err(serde::de::Error::custom),
            _ => Err(serde::de::Error::custom("时间戳必须是整数或十进制字符串")),
        }
    }
    pub mod opt {
        use super::*;
        pub fn serialize<S: Serializer>(v: &Option<i64>, s: S) -> Result<S::Ok, S::Error> {
            match v {
                Some(x) => super::serialize(x, s),
                None => s.serialize_none(),
            }
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
            let v = Option::<Value>::deserialize(d)?;
            match v {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Number(n)) => n.as_i64().map(Some).ok_or_else(|| serde::de::Error::custom("非整数")),
                Some(Value::String(s)) => s.trim().parse::<i64>().map(Some).map_err(serde::de::Error::custom),
                _ => Err(serde::de::Error::custom("时间戳格式错误")),
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaRef {
    pub id: String,
    pub path: String,
    /// 素材库里的稳定 ID（工程脱离数据库也能用 path 重连）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_id: Option<String>,
    /// 媒体版本，替换文件后递增；重连时核对。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_version: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub sar: Rational,
    #[serde(default)]
    pub rotation: i32,
    pub time_base: Rational,
    #[serde(with = "pts_serde")]
    pub start_pts: i64,
    #[serde(with = "pts_serde")]
    pub duration_pts: i64,
    pub fps: Rational,
    pub video_stream: u32,
    pub audio_stream: Option<u32>,
    /// 建立引用时记录的源文件身份（大小、修改时间、卷与文件号、内容签名）。
    /// 导出前、入队、开始读取与发布前逐次核对，防止同路径被换成另一个文件。旧工程没有这一项。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ident: Option<SourceIdent>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 源文件身份快照。字段缺失（如文件系统不提供文件号）时只比较可得的部分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceIdent {
    pub size: u64,
    pub mtime_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sig: Option<String>,
}

impl MediaRef {
    pub fn geometry(&self) -> SourceGeometry {
        SourceGeometry { width: self.width, height: self.height, sar: self.sar, rotation: self.rotation }
    }
    pub fn end_pts(&self) -> i64 {
        self.start_pts.saturating_add(self.duration_pts)
    }
    /// 源 PTS → 秒（相对文件零点，不减 start_pts）。
    pub fn pts_to_sec(&self, pts: i64) -> Result<Rational, crate::rational::RationalError> {
        self.time_base.mul_int(pts)
    }
    /// 界面秒数 = (pts − start_pts) × time_base
    pub fn ui_sec(&self, pts: i64) -> Result<Rational, crate::rational::RationalError> {
        self.time_base.mul_int(pts - self.start_pts)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    Cut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub id: String,
    pub media_id: String,
    #[serde(with = "pts_serde")]
    pub in_pts: i64,
    #[serde(with = "pts_serde")]
    pub out_pts: i64,
    pub fit: Fit,
    pub speed: Rational,
    #[serde(default)]
    pub locked: bool,
    pub transition: Transition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<EffectSpec>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioOut {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub missing: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputSpec {
    pub width: u32,
    pub height: u32,
    pub sar: Rational,
    pub fps: Rational,
    pub container: String,
    pub codec: String,
    pub pixel_format: String,
    pub audio: AudioOut,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl OutputSpec {
    pub fn default_for(canvas: Canvas) -> Self {
        OutputSpec {
            width: canvas.width,
            height: canvas.height,
            sar: Rational::ONE,
            fps: Rational::int(60),
            container: "mp4".into(),
            codec: "h264".into(),
            pixel_format: "yuv420p".into(),
            audio: AudioOut { codec: "aac".into(), sample_rate: 48000, channels: 2, missing: "pad_silence".into() },
            extra: BTreeMap::new(),
        }
    }
    pub fn canvas(&self) -> Result<Canvas, crate::canvas::CanvasError> {
        Canvas::new(self.width, self.height)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemplateProvenance {
    pub id: String,
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    pub source: String,
    #[serde(default)]
    pub synthetic: bool,
    pub template: Option<TemplateProvenance>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectV1 {
    pub version: u32,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub media: Vec<MediaRef>,
    pub timeline: Vec<Segment>,
    pub output: OutputSpec,
    pub provenance: Provenance,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectError {
    #[error("工程版本 {0} 高于支持的 {PROJECT_VERSION}，只能只读打开")]
    NewerVersion(u32),
    #[error("工程版本无效：{0}")]
    BadVersion(u32),
    #[error("片段 ID 重复：{0}")]
    DuplicateSegment(String),
    #[error("素材 ID 重复：{0}")]
    DuplicateMedia(String),
    #[error("片段 {0} 引用了不存在的素材 {1}")]
    MissingMedia(String, String),
    #[error("片段 {0} 的区间无效（需要 入点 < 出点，且在素材范围内）")]
    BadRange(String),
    #[error("片段 {0} 的倍速只支持 1 倍")]
    UnsupportedSpeed(String),
    #[error("输出尺寸无效：{0}")]
    BadOutput(String),
    #[error("时间换算溢出")]
    Overflow,
    #[error("JSON 解析失败：{0}")]
    Json(String),
}

impl From<crate::rational::RationalError> for ProjectError {
    fn from(_: crate::rational::RationalError) -> Self {
        ProjectError::Overflow
    }
}

impl ProjectV1 {
    /// 时间线实际引用的素材 ID。移出时间线的素材仍保留在 media 里（撤销需要），
    /// 但离线/变更判断与导出依赖只看这个集合。
    pub fn used_media_ids(&self) -> std::collections::BTreeSet<String> {
        self.timeline.iter().map(|s| s.media_id.clone()).collect()
    }

    pub fn from_json(s: &str) -> Result<Self, ProjectError> {
        // 先看版本号：高版本只读，不尝试按 v1 解析
        let v: Value = serde_json::from_str(s).map_err(|e| ProjectError::Json(e.to_string()))?;
        let ver = v.get("version").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        if ver > PROJECT_VERSION {
            return Err(ProjectError::NewerVersion(ver));
        }
        if ver == 0 {
            return Err(ProjectError::BadVersion(ver));
        }
        let p: ProjectV1 = serde_json::from_value(v).map_err(|e| ProjectError::Json(e.to_string()))?;
        p.validate()?;
        Ok(p)
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("ProjectV1 序列化不会失败")
    }

    pub fn media(&self, id: &str) -> Option<&MediaRef> {
        self.media.iter().find(|m| m.id == id)
    }

    pub fn validate(&self) -> Result<(), ProjectError> {
        if self.version != PROJECT_VERSION {
            return Err(ProjectError::BadVersion(self.version));
        }
        let mut ids = HashSet::new();
        for m in &self.media {
            if !ids.insert(&m.id) {
                return Err(ProjectError::DuplicateMedia(m.id.clone()));
            }
        }
        let mut seg_ids = HashSet::new();
        for s in &self.timeline {
            if !seg_ids.insert(&s.id) {
                return Err(ProjectError::DuplicateSegment(s.id.clone()));
            }
            let m = self.media(&s.media_id).ok_or_else(|| ProjectError::MissingMedia(s.id.clone(), s.media_id.clone()))?;
            if s.in_pts >= s.out_pts || s.in_pts < m.start_pts || s.out_pts > m.end_pts() {
                return Err(ProjectError::BadRange(s.id.clone()));
            }
            if s.speed != Rational::ONE {
                return Err(ProjectError::UnsupportedSpeed(s.id.clone()));
            }
        }
        self.output.canvas().map_err(|e| ProjectError::BadOutput(e.to_string()))?;
        if self.output.fps.num <= 0 {
            return Err(ProjectError::BadOutput("帧率".into()));
        }
        Ok(())
    }

    /// 片段精确时长（秒）= (out − in) × time_base ÷ speed
    pub fn segment_duration(&self, s: &Segment) -> Result<Rational, ProjectError> {
        let m = self.media(&s.media_id).ok_or_else(|| ProjectError::MissingMedia(s.id.clone(), s.media_id.clone()))?;
        Ok(m.time_base.mul_int(s.out_pts - s.in_pts)?.div(s.speed)?)
    }

    pub fn total_duration(&self) -> Result<Rational, ProjectError> {
        let mut t = Rational::ZERO;
        for s in &self.timeline {
            t = t.add(self.segment_duration(s)?)?;
        }
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");

    #[test]
    fn parse_sample_and_roundtrip() {
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        assert_eq!(p.timeline.len(), 3);
        assert_eq!(p.total_duration().unwrap(), Rational::int(30));
        let back = ProjectV1::from_json(&p.to_json_pretty()).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn rejects_bad() {
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.timeline[1].id = "seg-1".into();
        assert!(matches!(p.validate(), Err(ProjectError::DuplicateSegment(_))));
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.timeline[0].out_pts = p.timeline[0].in_pts;
        assert!(matches!(p.validate(), Err(ProjectError::BadRange(_))));
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.timeline[0].media_id = "zz".into();
        assert!(matches!(p.validate(), Err(ProjectError::MissingMedia(_, _))));
        let mut v: Value = serde_json::from_str(SAMPLE).unwrap();
        v["version"] = 2.into();
        assert!(matches!(ProjectV1::from_json(&v.to_string()), Err(ProjectError::NewerVersion(2))));
    }

    #[test]
    fn unknown_fields_and_big_pts_preserved() {
        let mut v: Value = serde_json::from_str(SAMPLE).unwrap();
        v["future_field"] = serde_json::json!({"x": 1});
        v["timeline"][0]["effects"] = serde_json::json!([{"kind": "lut", "plugin": "x.cube", "params": {"a": 1}}]);
        v["media"][0]["duration_pts"] = "90071992547409990".into();
        let p = ProjectV1::from_json(&v.to_string()).unwrap();
        let out: Value = serde_json::from_str(&p.to_json_pretty()).unwrap();
        assert_eq!(out["future_field"]["x"], 1);
        assert_eq!(out["timeline"][0]["effects"][0]["kind"], "lut");
        assert_eq!(out["media"][0]["duration_pts"], "90071992547409990");
    }
}
