//! vm-media：媒体探测、渲染计划编译、编码器探测、导出与成片校验。生产与自动测试共用同一实现。

pub mod compile;
pub mod encoders;
pub mod export;
pub mod probe;
pub mod thumbs;
pub mod tools;
pub mod verify;

pub use encoders::{Encoder, EncoderReport};
pub use export::{run_export, ExportOutcome, ExportRequest, Phase};
pub use probe::{probe, Probe};
pub use tools::MediaTools;
