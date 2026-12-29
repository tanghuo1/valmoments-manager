//! 后台时降低 WebView2 内存目标：主窗口失去焦点（玩家切回游戏、最小化）且没有在播放时，
//! 把 WebView2 的内存使用目标设为 Low（浏览器进程会主动回收缓存）；重新获得焦点时恢复 Normal。
//! 只影响界面进程的缓存，不影响后台任务。可用环境变量 VM_NO_MEM_TRIM=1 关闭，便于前后对照实测。
use std::sync::Arc;
use tauri::Manager;

pub fn install(app: &tauri::App) {
    if std::env::var_os("VM_NO_MEM_TRIM").is_some() {
        return;
    }
    let Some(w) = app.get_webview_window("main") else { return };
    let w2 = w.clone();
    w.on_window_event(move |e| {
        if let tauri::WindowEvent::Focused(focused) = e {
            let playing = w2
                .app_handle()
                .try_state::<Arc<crate::state::AppState>>()
                .map_or(false, |s| s.playing.load(std::sync::atomic::Ordering::SeqCst));
            set_low(&w2, !*focused && !playing);
        }
    });
}

#[cfg(windows)]
fn set_low(w: &tauri::WebviewWindow, low: bool) {
    let _ = w.with_webview(move |wv| unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        use windows::core::Interface;
        if let Ok(core) = wv.controller().CoreWebView2() {
            if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
                let _ = c19.SetMemoryUsageTargetLevel(if low {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                });
            }
        }
    });
}

#[cfg(not(windows))]
fn set_low(_w: &tauri::WebviewWindow, _low: bool) {}
