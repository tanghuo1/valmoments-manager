//! vm-core：ValMoments 的纯 Rust 业务核心，可脱离 UI、数据库和媒体工具测试。

pub mod canvas;
pub mod edit;
pub mod ext;
pub mod frame;
pub mod plan;
pub mod project;
pub mod rational;
pub mod template;

pub use canvas::{Canvas, Fit, Layout, SourceGeometry};
pub use edit::{Edit, EditError, EditSession};
pub use plan::RenderPlan;
pub use project::{MediaRef, ProjectV1, Segment, SourceIdent};
pub use rational::Rational;
pub use template::TemplateV1;

/// 面向玩家的统一错误码（与前端约定）。
pub mod codes {
    pub const SOURCE_OFFLINE: &str = "SOURCE_OFFLINE";
    pub const STALE_REVISION: &str = "STALE_REVISION";
    pub const UNSUPPORTED_STREAM: &str = "UNSUPPORTED_STREAM";
    pub const NO_ENCODER: &str = "NO_ENCODER";
    pub const DISK_FULL: &str = "DISK_FULL";
    pub const OUTPUT_CHANGED: &str = "OUTPUT_CHANGED";
    pub const CANCELLED: &str = "CANCELLED";
    pub const NOT_FOUND: &str = "NOT_FOUND";
    pub const INVALID: &str = "INVALID";
    pub const IO: &str = "IO";
}

/// 跨端错误格式 {code, message, entity_id, retryable, details}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct AppError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub entity_id: Option<String>,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub details: serde_json::Value,
}

impl AppError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        AppError { code: code.into(), message: message.into(), entity_id: None, retryable: false, details: serde_json::Value::Null }
    }
    pub fn entity(mut self, id: impl Into<String>) -> Self {
        self.entity_id = Some(id.into());
        self
    }
    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for AppError {}

#[cfg(test)]
mod gate_selftest {
    /// CI 失败注入：设置 VM_INJECT_FAIL=1 时这条断言必然失败，用来证明 verify.ps1 与工作流能识别失败并阻止放行。
    /// 平时不设置，测试正常通过。
    #[test]
    fn injected_failure_is_detected() {
        assert!(std::env::var_os("VM_INJECT_FAIL").is_none(), "注入的失败断言（VM_INJECT_FAIL）");
    }
}
