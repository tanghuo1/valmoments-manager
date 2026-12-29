//! 源文件身份：建立引用时记录，导出各阶段核对。
//!
//! 只比较元数据与一小段内容（64 KiB），不做全文件散列，也不逐帧读文件。
//! 判定：
//! - 文件不在 → Offline
//! - 卷/文件号不同，或内容签名不同 → Replaced（同路径换成了另一个文件，包括原子替换与同文件号整体改写）
//! - 文件号与签名相同但大小或修改时间变了 → Changing（仍在写入或被局部改写），同样拒绝，提示稍后重试或重新连接

use crate::paths;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use vm_core::SourceIdent;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    Offline,
    Replaced(String),
    Changing(String),
}

impl Mismatch {
    pub fn message(&self, name: &str) -> String {
        match self {
            Mismatch::Offline => format!("素材离线：{name}"),
            Mismatch::Replaced(w) => format!("素材已被换成另一个文件（{w}）：{name}，请重新连接核对后再导出"),
            Mismatch::Changing(w) => format!("素材仍在写入或已被修改（{w}）：{name}，请稍后重试或重新连接"),
        }
    }
}

fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// 读取磁盘上的当前身份。
pub fn capture(p: &Path) -> Option<SourceIdent> {
    let m = std::fs::metadata(p).ok()?;
    if !m.is_file() {
        return None;
    }
    let (vol, fid) = paths::file_identity(p).map_or((None, None), |(a, b)| (Some(a), Some(b)));
    Some(SourceIdent { size: m.len(), mtime_ms: mtime(&m), volume_id: vol, file_id: fid, content_sig: paths::content_sig(p) })
}

/// 素材库里记录的身份（扫描时写入）。签名为空的旧记录：若磁盘元数据与库一致，用磁盘签名补上。
pub fn from_db(c: &Connection, clip_id: &str) -> Option<SourceIdent> {
    let row: Option<(String, i64, i64, Option<String>, Option<String>, Option<String>)> = c
        .query_row("SELECT path, size, mtime_ms, volume_id, file_id, content_sig FROM clips WHERE id=?1", params![clip_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()
        .ok()
        .flatten();
    let (path, size, mt, vol, fid, sig) = row?;
    let mut id = SourceIdent { size: size as u64, mtime_ms: mt, volume_id: vol, file_id: fid, content_sig: sig };
    if id.content_sig.is_none() {
        if let Some(now) = capture(Path::new(&path)) {
            if check(&id, Path::new(&path)).is_ok() {
                id.content_sig = now.content_sig;
            }
        }
    }
    Some(id)
}

/// 核对磁盘当前文件与期望身份。
pub fn check(expected: &SourceIdent, p: &Path) -> Result<(), Mismatch> {
    let Some(now) = capture(p) else { return Err(Mismatch::Offline) };
    let fid_differs = match (&expected.volume_id, &expected.file_id, &now.volume_id, &now.file_id) {
        (Some(a), Some(b), Some(c), Some(d)) => a != c || b != d,
        _ => false,
    };
    if fid_differs {
        return Err(Mismatch::Replaced("文件号不同".into()));
    }
    if let (Some(a), Some(b)) = (&expected.content_sig, &now.content_sig) {
        if a != b {
            return Err(Mismatch::Replaced("内容不同".into()));
        }
    }
    if now.size != expected.size {
        return Err(Mismatch::Changing(format!("大小 {} → {}", expected.size, now.size)));
    }
    if now.mtime_ms != expected.mtime_ms {
        return Err(Mismatch::Changing("修改时间不同".into()));
    }
    Ok(())
}

/// 一组源文件的核对（导出计划里时间线实际用到的素材）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Guard {
    pub media_id: String,
    pub path: String,
    pub ident: SourceIdent,
}

pub fn check_all(guards: &[Guard]) -> Result<(), (String, Mismatch)> {
    for g in guards {
        check(&g.ident, Path::new(&g.path)).map_err(|e| (g.media_id.clone(), e))?;
    }
    Ok(())
}

/// 导出期间固定来源：Windows 上以「只允许别人读」的共享方式打开，替换、改写、删除都会失败；
/// 其他平台无法强制，只靠前后核对。返回的句柄在导出结束后释放。
pub struct Pin(#[allow(dead_code)] Vec<std::fs::File>);

pub fn pin(guards: &[Guard]) -> Result<Pin, (String, String)> {
    let mut v = Vec::new();
    for g in guards {
        let f = open_shared_read(Path::new(&g.path)).map_err(|e| (g.media_id.clone(), e.to_string()))?;
        v.push(f);
    }
    Ok(Pin(v))
}

#[cfg(windows)]
fn open_shared_read(p: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(p)
}

#[cfg(not(windows))]
fn open_shared_read(p: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, seed: u8, len: usize) {
        let v: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
        std::fs::write(p, v).unwrap();
    }

    #[test]
    fn s3_identity_offline_replaced_changing() {
        let dir = std::env::temp_dir().join(format!("vmident-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.mp4");
        write(&a, 1, 300_000);
        let id = capture(&a).unwrap();
        assert!(check(&id, &a).is_ok(), "稳定源对照组");
        // 原子替换（新文件号）
        let b = dir.join("b.tmp");
        write(&b, 2, 300_000);
        std::fs::rename(&b, &a).unwrap();
        assert!(matches!(check(&id, &a), Err(Mismatch::Replaced(_))));
        // 同文件号整体改写（大小相同、内容不同）
        let id2 = capture(&a).unwrap();
        {
            use std::io::{Seek, SeekFrom, Write};
            let mut f = std::fs::OpenOptions::new().write(true).open(&a).unwrap();
            f.seek(SeekFrom::Start(0)).unwrap();
            let v: Vec<u8> = (0..300_000).map(|i| (i as u8).wrapping_mul(7).wrapping_add(9)).collect();
            f.write_all(&v).unwrap();
        }
        assert!(matches!(check(&id2, &a), Err(Mismatch::Replaced(_))));
        // 末尾追加（仍在写入）
        let id3 = capture(&a).unwrap();
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
            f.write_all(&[0u8; 4096]).unwrap();
        }
        assert!(matches!(check(&id3, &a), Err(Mismatch::Changing(_))));
        std::fs::remove_file(&a).unwrap();
        assert_eq!(check(&id3, &a), Err(Mismatch::Offline));
    }
}
