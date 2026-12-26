//! 定位随包的 ffmpeg / ffprobe 并以无窗口方式运行。

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[derive(Debug, Clone)]
pub struct MediaTools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("找不到媒体工具 {0}（安装可能不完整）")]
    Missing(String),
    #[error("运行 {0} 失败：{1}")]
    Spawn(String, std::io::Error),
    #[error("{tool} 退出码 {code:?}：{stderr}")]
    Failed { tool: String, code: Option<i32>, stderr: String },
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

impl MediaTools {
    /// 查找顺序：环境变量 VM_FFMPEG_DIR → 可执行文件旁的 ffmpeg/ 子目录 → 可执行文件同目录 → PATH（仅开发/测试）。
    pub fn locate() -> Result<Self, ToolError> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(d) = std::env::var("VM_FFMPEG_DIR") {
            dirs.push(PathBuf::from(d));
        }
        if let Ok(me) = std::env::current_exe() {
            if let Some(d) = me.parent() {
                dirs.push(d.join("ffmpeg"));
                dirs.push(d.to_path_buf());
            }
        }
        for d in &dirs {
            let (f, p) = (d.join(exe("ffmpeg")), d.join(exe("ffprobe")));
            if f.is_file() && p.is_file() {
                return Ok(MediaTools { ffmpeg: f, ffprobe: p });
            }
        }
        if std::env::var("VM_ALLOW_PATH_FFMPEG").is_ok() || cfg!(test) {
            if let (Some(f), Some(p)) = (which(&exe("ffmpeg")), which(&exe("ffprobe"))) {
                return Ok(MediaTools { ffmpeg: f, ffprobe: p });
            }
        }
        Err(ToolError::Missing("ffmpeg/ffprobe".into()))
    }

    pub fn from_dir(d: &Path) -> Result<Self, ToolError> {
        let (f, p) = (d.join(exe("ffmpeg")), d.join(exe("ffprobe")));
        if f.is_file() && p.is_file() {
            Ok(MediaTools { ffmpeg: f, ffprobe: p })
        } else {
            Err(ToolError::Missing(d.display().to_string()))
        }
    }

    pub fn ffmpeg_cmd(&self) -> Command {
        quiet(Command::new(&self.ffmpeg))
    }
    pub fn ffprobe_cmd(&self) -> Command {
        quiet(Command::new(&self.ffprobe))
    }

    pub fn run(&self, mut cmd: Command, tool: &str) -> Result<Output, ToolError> {
        cmd.stdin(Stdio::null());
        let out = cmd.output().map_err(|e| ToolError::Spawn(tool.into(), e))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: String = err.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
            return Err(ToolError::Failed { tool: tool.into(), code: out.status.code(), stderr: tail });
        }
        Ok(out)
    }

    pub fn version(&self) -> String {
        let mut c = self.ffmpeg_cmd();
        c.arg("-hide_banner").arg("-version");
        self.run(c, "ffmpeg")
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string())
            .unwrap_or_default()
    }
}

/// Windows 下不弹黑窗。
pub fn quiet(mut c: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.stdin(Stdio::null());
    c
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}
