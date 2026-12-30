//! vm-library：本地素材库。所有文件访问以 Rust 端登记的 clip_id 为准。

pub mod aclos;
pub mod annotate;
pub mod clips;
pub mod db;
pub mod drafts;
pub mod fileops;
pub mod identity;
pub mod legacy;
pub mod mapping;
pub mod matchsync;
pub mod paths;
pub mod reconnect;
pub mod scan;
pub mod search;
pub mod workspace;

/// 本应用生成的临时/缓存文件名，永不作为游戏录像入库。
pub fn is_internal_name(name: &str) -> bool {
    name.starts_with(".vm-") || name.ends_with(".partial.mp4")
}
