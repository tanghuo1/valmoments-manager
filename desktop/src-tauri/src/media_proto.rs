//! 媒体协议：WebView2 直放原片。只接受已登记的 (clip_id, 媒体版本)；HTTP 范围语义（206/416），
//! 每次只读请求的那一段（开放式请求最多 2 MiB），绝不把整片读进内存。另有封面协议 vmthumb。

use crate::state::{AppState, MediaEntry};
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use tauri::http::{Request, Response, StatusCode};

pub const MAX_CHUNK: u64 = 2 * 1024 * 1024;

fn query(uri: &tauri::http::Uri, key: &str) -> Option<String> {
    uri.query()?.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| v.to_string())
    })
}

fn clip_from_path(uri: &tauri::http::Uri) -> String {
    uri.path().trim_start_matches('/').split('/').next().unwrap_or("").to_string()
}

fn resp(status: StatusCode, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder().status(status).header("Access-Control-Allow-Origin", "*").header("Cache-Control", "no-store").body(body).unwrap()
}

/// 解析 Range 头，返回闭区间 [start, end]。None = 无效（416）。
pub fn parse_range(h: Option<&str>, size: u64) -> Option<(u64, u64)> {
    if size == 0 {
        return None;
    }
    let Some(h) = h else { return Some((0, (MAX_CHUNK - 1).min(size - 1))) };
    let spec = h.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None; // 不支持多段
    }
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return None;
        }
        let n = n.min(size).min(MAX_CHUNK);
        return Some((size - n, size - 1));
    }
    let start: u64 = a.parse().ok()?;
    if start >= size {
        return None;
    }
    let end = if b.is_empty() { (start + MAX_CHUNK - 1).min(size - 1) } else { b.parse::<u64>().ok()?.min(size - 1) };
    if end < start {
        return None;
    }
    // 显式请求的大段也按上限切，浏览器会续请求
    Some((start, end.min(start + MAX_CHUNK - 1)))
}

pub fn handle_media(state: &Arc<AppState>, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let clip = clip_from_path(req.uri());
    let want_v: Option<i64> = query(req.uri(), "v").and_then(|v| v.parse().ok());
    let entry: Option<MediaEntry> = state.media.read().unwrap().get(&clip).cloned();
    let Some(entry) = entry else { return resp(StatusCode::NOT_FOUND, b"clip not registered".to_vec()) };
    if want_v.is_some() && want_v != Some(entry.version) {
        return resp(StatusCode::GONE, b"media version changed".to_vec());
    }
    let size = match std::fs::metadata(&entry.path) {
        Ok(m) => m.len(),
        Err(_) => return resp(StatusCode::NOT_FOUND, b"source offline".to_vec()),
    };
    let range_h = req.headers().get("range").and_then(|v| v.to_str().ok());
    let mut stats = state.media_stats.lock().unwrap();
    stats.requests += 1;
    let Some((start, end)) = parse_range(range_h, size) else {
        stats.status_416 += 1;
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header("Content-Range", format!("bytes */{size}"))
            .header("Accept-Ranges", "bytes")
            .body(Vec::new())
            .unwrap();
    };
    drop(stats);
    let len = end - start + 1;
    let mut buf = vec![0u8; len as usize];
    let r = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::open(&entry.path)?;
        f.seek(SeekFrom::Start(start))?;
        f.read_exact(&mut buf)
    })();
    if r.is_err() {
        return resp(StatusCode::INTERNAL_SERVER_ERROR, b"read failed".to_vec());
    }
    let mut stats = state.media_stats.lock().unwrap();
    stats.bytes += len;
    stats.status_206 += 1;
    stats.max_chunk = stats.max_chunk.max(len);
    drop(stats);
    let ext = entry.path.extension().and_then(|e| e.to_str()).unwrap_or("mp4").to_lowercase();
    let mime = match ext.as_str() {
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        _ => "video/mp4",
    };
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header("Content-Type", mime)
        .header("Accept-Ranges", "bytes")
        .header("Content-Range", format!("bytes {start}-{end}/{size}"))
        .header("Content-Length", len.to_string())
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "no-store")
        .body(buf)
        .unwrap()
}

/// 封面：按 (素材, 媒体版本, 时间, 宽度) 缓存；生成并发最多 2 个，播放时让路。
pub fn handle_thumb(state: &Arc<AppState>, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let clip = clip_from_path(req.uri());
    let t_ms: i64 = query(req.uri(), "t").and_then(|v| v.parse().ok()).unwrap_or(-1);
    let w: u32 = query(req.uri(), "w").and_then(|v| v.parse().ok()).unwrap_or(320).clamp(64, 1280);
    let info = {
        let c = state.db.lock().unwrap();
        vm_library::clips::get(&c, &clip).ok().flatten()
    };
    let Some(info) = info else { return resp(StatusCode::NOT_FOUND, Vec::new()) };
    let key = format!("thumb:{}:{}:{}:{}", info.id, info.media_version, t_ms, w);
    let hit = {
        let c = state.db.lock().unwrap();
        vm_library::clips::cache_hit(&c, &key).ok().flatten()
    };
    let path = match hit {
        Some(p) => std::path::PathBuf::from(p),
        None => {
            let Ok(tools) = state.tools() else { return resp(StatusCode::SERVICE_UNAVAILABLE, Vec::new()) };
            // 并发闸门
            let (lock, cv) = &*state.thumb_sem;
            {
                let mut n = lock.lock().unwrap();
                while *n >= 2 {
                    n = cv.wait(n).unwrap();
                }
                *n += 1;
            }
            let dur = info
                .probe_json
                .as_deref()
                .and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
                .and_then(|v| v["duration_sec"].as_array().and_then(|a| Some(a[0].as_f64()? / a[1].as_f64()?)));
            let sec = if t_ms >= 0 { t_ms as f64 / 1000.0 } else { dur.map(|d| (d * 0.4).min(8.0)).unwrap_or(1.0) };
            let out = state.paths.cache.join("thumbs").join(format!("{:016x}.jpg", vm_library::scan::fxhash(&key)));
            let r = vm_media::thumbs::extract_frame(tools, std::path::Path::new(&info.path), sec, w, &out);
            {
                let mut n = lock.lock().unwrap();
                *n -= 1;
                cv.notify_one();
            }
            if r.is_err() {
                return resp(StatusCode::UNPROCESSABLE_ENTITY, Vec::new());
            }
            let bytes = std::fs::metadata(&out).map(|m| m.len() as i64).unwrap_or(0);
            let c = state.db.lock().unwrap();
            let _ = vm_library::clips::touch_cache(&c, &key, "thumb", &out.to_string_lossy(), bytes, Some(&info.id));
            let _ = vm_library::clips::evict(&c, "thumb", 512 * 1024 * 1024, std::slice::from_ref(&key));
            out
        }
    };
    match std::fs::read(&path) {
        Ok(b) => Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "image/jpeg")
            .header("Cache-Control", "max-age=31536000, immutable")
            .body(b)
            .unwrap(),
        Err(_) => resp(StatusCode::NOT_FOUND, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        let s = 10_000_000;
        assert_eq!(parse_range(Some("bytes=0-"), s), Some((0, MAX_CHUNK - 1)));
        assert_eq!(parse_range(Some("bytes=100-199"), s), Some((100, 199)));
        assert_eq!(parse_range(Some("bytes=-500"), s), Some((s - 500, s - 1)));
        assert_eq!(parse_range(Some("bytes=9999999-"), s), Some((9_999_999, 9_999_999)));
        assert_eq!(parse_range(Some("bytes=10000000-"), s), None);
        assert_eq!(parse_range(Some("bytes=5-1"), s), None);
        assert_eq!(parse_range(Some("bytes=0-1,5-6"), s), None);
        assert_eq!(parse_range(Some("items=0-1"), s), None);
    }
}
