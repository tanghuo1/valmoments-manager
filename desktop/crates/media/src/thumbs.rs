//! 封面与缩略帧：ffmpeg 单帧抽取，写到缓存目录（调用方管理配额与淘汰）。

use crate::tools::MediaTools;
use std::path::Path;

/// 在 `sec` 处抽一帧，缩放到宽 `width`（高按 DAR 等比，偶数），JPEG 写入 `out`。
pub fn extract_frame(tools: &MediaTools, src: &Path, sec: f64, width: u32, out: &Path) -> Result<(), String> {
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = out.with_extension("part.jpg");
    let mut c = tools.ffmpeg_cmd();
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-ss", &format!("{:.3}", sec.max(0.0)), "-i"])
        .arg(src)
        .args(["-frames:v", "1", "-vf", &format!("scale={width}:-2:flags=bilinear",), "-q:v", "5", "-f", "mjpeg"])
        .arg(&tmp);
    tools.run(c, "ffmpeg").map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())
}

/// 快速改比例（仅单段整片、无效果、可封装时允许）：改 H.264 码流 SAR 并复制。
/// 写后复测容器显示比，失败返回错误，由调用方提示改用真实拉伸；绝不自动替代真实拉伸。
/// 带旋转元数据的源一律拒绝（只改码流 SAR 不处理旋转，显示比会错），不写出文件。
pub fn quick_sar(tools: &MediaTools, src: &Path, sar: (u32, u32), out: &Path, expect_dar: (u32, u32)) -> Result<(), String> {
    let rotation = crate::probe::probe(tools, src).map_err(|e| e.to_string())?.video.rotation;
    if rotation.rem_euclid(360) != 0 {
        return Err(format!("源视频带 {rotation}° 旋转，快速改比例不处理旋转，请改用真实拉伸"));
    }
    let mut c = tools.ffmpeg_cmd();
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(src)
        .args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-bsf:v"])
        .arg(format!("h264_metadata=sample_aspect_ratio={}/{}", sar.0, sar.1))
        .args(["-aspect", &format!("{}:{}", expect_dar.0, expect_dar.1), "-movflags", "+faststart"])
        .arg(out);
    tools.run(c, "ffmpeg").map_err(|e| e.to_string())?;
    let mut p = tools.ffprobe_cmd();
    p.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=display_aspect_ratio", "-of", "csv=p=0"]).arg(out);
    let o = tools.run(p, "ffprobe").map_err(|e| e.to_string())?;
    let dar = first_csv_field(&String::from_utf8_lossy(&o.stdout));
    if dar != format!("{}:{}", expect_dar.0, expect_dar.1) {
        let _ = std::fs::remove_file(out);
        return Err(format!("快速改比例后显示比为 {dar}，请改用真实拉伸"));
    }
    Ok(())
}

/// ffprobe `-of csv=p=0` 的首行首字段。带旋转等附加数据的流会多出字段（如 `16:9,`），只取比例本身。
fn first_csv_field(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).and_then(|l| l.split(',').next()).unwrap_or("").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::first_csv_field;

    #[test]
    fn quick_sar_dar_reading_ignores_trailing_fields() {
        assert_eq!(first_csv_field("16:9\n"), "16:9");
        assert_eq!(first_csv_field("16:9,\n"), "16:9");
        assert_eq!(first_csv_field("16:9,-90\n"), "16:9");
        assert_eq!(first_csv_field("\n4:3,\n16:9\n"), "4:3");
        assert_eq!(first_csv_field(""), "");
        assert_eq!(first_csv_field("N/A"), "N/A");
    }
}
