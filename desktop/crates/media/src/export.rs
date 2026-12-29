//! 导出执行：独占临时文件写入 → 解析进度 → 可取消（终止并回收子进程）→ 校验 → 无覆盖提交。

use crate::compile::export_args;
use crate::encoders::Encoder;
use crate::tools::{quiet, MediaTools};
use crate::verify::{verify_output, VerifyReport};
use serde::Serialize;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use vm_core::{codes, AppError, RenderPlan};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Running,
    Validating,
    Committing,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportOutcome {
    pub output: PathBuf,
    pub encoder: Encoder,
    pub millis: u64,
    pub verify: VerifyReport,
}

pub struct ExportRequest<'a> {
    pub plan: &'a RenderPlan,
    pub encoder: Encoder,
    pub out_dir: &'a Path,
    pub base_name: &'a str,
    pub job_id: &'a str,
    /// 测试用：覆盖剩余空间读数，模拟盘满（不填满真实硬盘）。生产代码传 None。
    pub free_space_override: Option<u64>,
    /// 源文件身份核对：开始读取前、编码结束后、发布成片前各调用一次。任一失败 → 删除本次临时文件，不发布。
    pub guard: Option<&'a (dyn Fn(GuardPoint) -> Result<(), AppError> + Sync)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardPoint {
    BeforeRead,
    AfterEncode,
    BeforePublish,
}

pub fn temp_path(out_dir: &Path, job_id: &str) -> PathBuf {
    out_dir.join(format!(".vm-export-{job_id}.partial.mp4"))
}

pub fn is_temp_name(name: &str) -> bool {
    name.starts_with(".vm-export-") && name.ends_with(".partial.mp4")
}

/// 估算输出大小（字节），用于空间检查。
pub fn estimate_bytes(plan: &RenderPlan) -> u64 {
    let px = plan.width as f64 * plan.height as f64 * plan.fps.to_f64();
    let vbps = (px * 0.12 * 1.5).clamp(2.5e6, 9e7);
    ((vbps + 192_000.0) / 8.0 * plan.total_duration.to_f64() * 1.2) as u64 + 1_000_000
}

/// 无覆盖提交：硬链接到目标名（存在则失败）再删临时文件；冲突自动编号。
pub fn commit_no_overwrite(tmp: &Path, out_dir: &Path, base: &str) -> std::io::Result<PathBuf> {
    let clean: String = base.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let clean = clean.trim().trim_end_matches('.').to_string();
    let clean = if clean.is_empty() { "ValMoments 导出".to_string() } else { clean };
    for n in 1..10_000 {
        let name = if n == 1 { format!("{clean}.mp4") } else { format!("{clean} ({n}).mp4") };
        let target = out_dir.join(name);
        match std::fs::hard_link(tmp, &target) {
            Ok(()) => {
                let _ = std::fs::remove_file(tmp);
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                // 不支持硬链接的文件系统（FAT/exFAT）：用 create_new 打开目标后复制
                if target.exists() {
                    continue;
                }
                let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&target) {
                    Ok(f) => f,
                    Err(e2) if e2.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(_) => return Err(e),
                };
                let mut src = std::fs::File::open(tmp)?;
                if let Err(e3) = std::io::copy(&mut src, &mut f) {
                    drop(f);
                    let _ = std::fs::remove_file(&target);
                    return Err(e3);
                }
                f.sync_all()?;
                drop(src);
                let _ = std::fs::remove_file(tmp);
                return Ok(target);
            }
        }
    }
    Err(std::io::Error::other("重名过多"))
}

pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free: u64 = 0;
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
        };
        if ok != 0 {
            Some(free)
        } else {
            None
        }
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0 {
            Some(s.f_bavail as u64 * s.f_frsize as u64)
        } else {
            None
        }
    }
}

fn err(code: &str, msg: impl Into<String>) -> AppError {
    AppError::new(code, msg)
}

/// 执行导出。`progress(phase, 0..=1)`。取消标志置位后尽快终止 ffmpeg 并清理本任务临时文件。
pub fn run_export(
    tools: &MediaTools,
    req: &ExportRequest,
    cancel: Arc<AtomicBool>,
    mut progress: impl FnMut(Phase, f32),
) -> Result<ExportOutcome, AppError> {
    let t0 = Instant::now();
    let plan = req.plan;
    for s in &plan.segments {
        if !Path::new(&s.path).is_file() {
            return Err(err(codes::SOURCE_OFFLINE, format!("源文件不可用：{}", s.media_id)).entity(s.segment_id.clone()));
        }
    }
    std::fs::create_dir_all(req.out_dir).map_err(|e| err(codes::IO, format!("无法创建输出目录：{e}")))?;
    let need = estimate_bytes(plan);
    if let Some(free) = req.free_space_override.or_else(|| free_space(req.out_dir)) {
        if free < need {
            return Err(err(codes::DISK_FULL, format!("目标盘剩余 {} MB，预计需要 {} MB", free / 1_048_576, need / 1_048_576)));
        }
    }
    let tmp = temp_path(req.out_dir, req.job_id);
    let _ = std::fs::remove_file(&tmp);
    if let Some(g) = req.guard {
        g(GuardPoint::BeforeRead)?;
    }
    let args = export_args(plan, &req.encoder, &tmp);
    let mut cmd = quiet(std::process::Command::new(&tools.ffmpeg));
    cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| err(codes::IO, format!("无法启动 ffmpeg：{e}")))?;
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let total = plan.total_frames.max(1) as f32;
    let (tx, rx) = std::sync::mpsc::channel::<f32>();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(v) = line.strip_prefix("frame=") {
                if let Ok(f) = v.trim().parse::<f32>() {
                    let _ = tx.send(f);
                }
            }
        }
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let mut last = Instant::now() - Duration::from_secs(1);
    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            let _ = err_reader.join();
            let _ = std::fs::remove_file(&tmp);
            return Err(err(codes::CANCELLED, "已取消"));
        }
        while let Ok(f) = rx.try_recv() {
            if last.elapsed() >= Duration::from_millis(100) {
                progress(Phase::Running, (f / total).min(0.99));
                last = Instant::now();
            }
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = child.kill();
                return Err(err(codes::IO, format!("等待 ffmpeg 失败：{e}")));
            }
        }
    };
    let _ = reader.join();
    let stderr_s = err_reader.join().unwrap_or_default();
    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        let low = stderr_s.to_lowercase();
        let code = if low.contains("no space left") || low.contains("not enough space") || low.contains("disk full") {
            codes::DISK_FULL
        } else if low.contains(req.encoder.ffmpeg_name()) || low.contains("encoder") || low.contains("nvenc") || low.contains("amf") {
            codes::NO_ENCODER
        } else {
            codes::IO
        };
        let tail: String = stderr_s.chars().rev().take(800).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(err(code, format!("编码失败（{}）：{}", req.encoder.label(), tail.trim())).retryable());
    }
    if cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err(codes::CANCELLED, "已取消"));
    }
    if let Some(g) = req.guard {
        if let Err(e) = g(GuardPoint::AfterEncode) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    progress(Phase::Validating, 0.99);
    let verify = verify_output(tools, &tmp, plan).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(codes::IO, format!("成片校验失败：{e}")).retryable()
    })?;
    if !verify.ok {
        let _ = std::fs::remove_file(&tmp);
        return Err(err(codes::IO, format!("成片校验未通过：{}", verify.problems.join("；"))).retryable());
    }
    // 提交前再次检查取消；进入提交后不可取消
    progress(Phase::Committing, 1.0);
    if cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err(codes::CANCELLED, "已取消"));
    }
    if let Some(g) = req.guard {
        if let Err(e) = g(GuardPoint::BeforePublish) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    let out = commit_no_overwrite(&tmp, req.out_dir, req.base_name).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(codes::IO, format!("保存成片失败：{e}")).retryable()
    })?;
    Ok(ExportOutcome { output: out, encoder: req.encoder, millis: t0.elapsed().as_millis() as u64, verify })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commit_never_overwrites() {
        let d = std::env::temp_dir().join(format!("vmcommit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("集锦.mp4"), b"old").unwrap();
        for i in 0..2 {
            let t = d.join(format!("t{i}"));
            std::fs::write(&t, format!("new{i}")).unwrap();
            let p = commit_no_overwrite(&t, &d, "集锦").unwrap();
            assert!(!t.exists());
            assert_eq!(p.file_name().unwrap().to_str().unwrap(), format!("集锦 ({}).mp4", i + 2));
        }
        assert_eq!(std::fs::read(d.join("集锦.mp4")).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&d);
    }
}
