//! 基础版之后的扩展边界（VM-37～44）。本轮只定类型和接口，不提供实现，界面不显示假入口。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// 片段效果（调色、LUT、超分等）。未知 kind 原样保留；缺插件时提示并允许另存无效果副本。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectSpec {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 内置渲染器认识的效果。基础版为空：任何效果都会让导出提示「需要插件」。
pub const BUILTIN_EFFECTS: &[&str] = &[];

/// AI / 人工事件候选（VM-39/40）。源 PTS 用十进制字符串跨端无损传递。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventCandidate {
    pub clip_id: String,
    pub source_pts: String,
    pub category: String,
    pub confidence: f32,
    #[serde(default)]
    pub evidence: Vec<String>,
    pub model_version: String,
    /// manual / model / legacy
    pub origin: String,
}

/// 外部工程导出（VM-43 Shotcut）：从已解析工程单向生成，报告不能映射的效果。
pub trait ExternalProjectExporter {
    fn format_id(&self) -> &'static str;
    fn export(&self, project: &crate::project::ProjectV1) -> Result<ExternalExport, String>;
}

#[derive(Debug, Clone)]
pub struct ExternalExport {
    pub content: Vec<u8>,
    pub unmapped: Vec<String>,
}
