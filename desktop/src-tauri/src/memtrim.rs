//! 最小化时让 WebView2 进入低占用：把控制器设为不可见并请求挂起（TrySuspend），还原时恢复可见（挂起自动解除）。
//! 第六轮 D：针对「最小化后内存仍高」做的单变量实验；VM_HIDDEN_SUSPEND=0 关闭，用于同一安装包交替对照。
//! 播放中的页面 WebView2 会拒绝挂起（不影响声音与进度）；还原时以窗口事件与获得焦点两路恢复可见，避免白屏。

use std::sync::atomic::{AtomicBool, Ordering};

static HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn enabled() -> bool {
    std::env::var("VM_HIDDEN_SUSPEND").map_or(true, |v| v != "0")
}

#[cfg(windows)]
fn apply(win: &tauri::WebviewWindow, hide: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
    use windows_core::Interface;
    let _ = win.with_webview(move |wv| unsafe {
        let ctl = wv.controller();
        let _ = ctl.SetIsVisible(!hide);
        if hide {
            if let Ok(core) = ctl.CoreWebView2() {
                if let Ok(c3) = core.cast::<ICoreWebView2_3>() {
                    let h = webview2_com::TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                    let _ = c3.TrySuspend(&h);
                }
            }
        }
    });
}

#[cfg(not(windows))]
fn apply(_win: &tauri::WebviewWindow, _hide: bool) {}

/// 窗口大小或焦点变化时调用：最小化 → 隐藏并挂起；不再最小化 → 恢复可见
pub fn on_window_change(win: &tauri::WebviewWindow) {
    if !enabled() {
        return;
    }
    let minimized = win.is_minimized().unwrap_or(false);
    if minimized && !HIDDEN.swap(true, Ordering::SeqCst) {
        apply(win, true);
    } else if !minimized && HIDDEN.swap(false, Ordering::SeqCst) {
        apply(win, false);
    }
}
