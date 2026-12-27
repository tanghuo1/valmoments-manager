//! 路径规范化（Windows normcase 规则，所有平台一致，便于测试与迁移比对）与文件身份。

use std::path::Path;

/// Windows normcase：分隔符统一为反斜杠、合并重复分隔符、去掉末尾分隔符、转小写。
pub fn path_key(p: &str) -> String {
    let mut s: String = p.trim().replace('/', "\\");
    while s.contains("\\\\") && !s.starts_with("\\\\") {
        s = s.replace("\\\\", "\\");
    }
    // UNC 前缀保留，其余合并
    if let Some(rest) = s.strip_prefix("\\\\") {
        let mut r = rest.to_string();
        while r.contains("\\\\") {
            r = r.replace("\\\\", "\\");
        }
        s = format!("\\\\{r}");
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s.to_lowercase()
}

pub fn file_name(p: &str) -> String {
    p.rsplit(['/', '\\']).next().unwrap_or(p).to_string()
}

/// 文件身份 (卷, 文件号)。Windows 用卷序列号 + 文件索引；Unix 用 dev + ino。
pub fn file_identity(p: &Path) -> Option<(String, String)> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::*;
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        unsafe {
            let h = CreateFileW(
                w.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            let ok = GetFileInformationByHandle(h, &mut info);
            CloseHandle(h);
            if ok == 0 {
                return None;
            }
            let idx = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
            Some((format!("{:08x}", info.dwVolumeSerialNumber), format!("{idx:016x}")))
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(p).ok()?;
        Some((format!("{:x}", m.dev()), format!("{:x}", m.ino())))
    }
}

/// 内容签名：取文件 64 KiB 之后的 64 KiB（不足 128 KiB 取全文件）做摘要，再拼上大小以外的信息。
/// 原地续录只在末尾追加、并改写开头的封装头，这段数据不变；换成另一个文件则必然不同。
pub fn content_sig(p: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let mut buf = vec![0u8; 65536];
    let mut h = Sha256::new();
    if len >= 131072 {
        f.seek(SeekFrom::Start(65536)).ok()?;
        f.read_exact(&mut buf).ok()?;
        h.update(&buf);
    } else {
        let mut all = Vec::new();
        f.read_to_end(&mut all).ok()?;
        h.update(&all);
        h.update(b"small");
    }
    Some(hex::encode(&h.finalize()[..12]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normcase() {
        assert_eq!(path_key("C:/Users/A/视频//X.MP4"), "c:\\users\\a\\视频\\x.mp4");
        assert_eq!(path_key("C:\\Users\\A\\"), "c:\\users\\a");
        assert_eq!(path_key("\\\\nas\\share\\\\a.mp4"), "\\\\nas\\share\\a.mp4");
        assert_eq!(file_name("D:\\瓦 高光\\a b.mp4"), "a b.mp4");
    }
}
