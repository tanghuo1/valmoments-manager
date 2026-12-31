//! 最小化时让 WebView2 进入低占用：把控制器设为不可见并请求挂起（TrySuspend），还原时恢复可见（挂起自动解除）。
//! 第六轮 D：针对「最小化后内存仍高」做的单变量实验；VM_HIDDEN_SUSPEND=0 关闭，用于同一安装包交替对照（保留）。
//! 播放中的页面 WebView2 会拒绝挂起（不影响声音与进度）；还原时以窗口事件与获得焦点两路恢复可见，避免白屏。
//!
//! 第七轮 D：不再忽略任何系统调用与异步结果。每一步（派发到界面线程、SetIsVisible、取 CoreWebView2、转换接口、
//! 发起 TrySuspend、TrySuspend 完成回调的 HRESULT 与是否挂起）都记一条事件（内存环形 128 条 + 计数；
//! 设 VM_MEMTRIM_LOG=<文件> 时另追加 JSONL，供 scripts/minrestore-check.ps1 读取）。
//! 允许纠正状态：恢复可见失败时保留「待恢复」标记，下一次窗口事件（获得焦点、尺寸变化）再试；隐藏失败也照常在还原时设为可见。
//! 状态机与记录与平台无关（Linux 单测覆盖）；Windows 部分只负责把真实调用接到 [`Backend`]。

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;

pub fn enabled_from(v: Option<&str>) -> bool {
    v != Some("0")
}

pub fn enabled() -> bool {
    enabled_from(std::env::var("VM_HIDDEN_SUSPEND").ok().as_deref())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Hide,
    Show,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Event {
    pub seq: u64,
    pub t_ms: u64,
    pub op: Op,
    /// dispatch / set_visible / core / cast / try_suspend / suspend_done / resume_check
    pub step: &'static str,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct Counters {
    pub hide: u64,
    pub show: u64,
    pub show_retry: u64,
    pub suspend_requested: u64,
    pub suspended: u64,
    pub suspend_rejected: u64,
    pub errors: u64,
}

/// 平台调用。每个方法返回该系统调用的结果；异步完成经 `done` 回报（是否挂起，或错误码）。
/// 非 Windows 构建只有单测使用（产品路径的 dispatch 是空操作）。
#[cfg_attr(not(windows), allow(dead_code))]
pub trait Backend {
    fn set_visible(&self, visible: bool) -> Result<(), String>;
    /// 同步部分：取 CoreWebView2、转换 ICoreWebView2_3、发起 TrySuspend。返回失败的那一步与原因
    fn try_suspend(&self, done: Box<dyn FnOnce(Result<bool, String>) + Send>) -> Result<(), (&'static str, String)>;
}

#[derive(Default)]
pub struct Machine {
    /// 已请求隐藏（最小化）
    pub hidden: bool,
    /// 上次恢复可见失败，等下一次非最小化的窗口事件重试
    pub needs_show: bool,
    pub seq: u64,
    pub events: VecDeque<Event>,
    pub counters: Counters,
    t0: Option<std::time::Instant>,
    log: Option<std::path::PathBuf>,
}

const CAP: usize = 128;

impl Machine {
    pub fn with_log(log: Option<std::path::PathBuf>) -> Self {
        Machine { log, ..Default::default() }
    }

    /// 窗口事件 → 要做的操作（纯状态机）。关闭开关时什么也不做。
    pub fn decide(&mut self, minimized: bool, enabled: bool) -> Option<Op> {
        if !enabled {
            return None;
        }
        if minimized && !self.hidden {
            self.hidden = true;
            self.counters.hide += 1;
            return Some(Op::Hide);
        }
        if !minimized && (self.hidden || self.needs_show) {
            if !self.hidden {
                self.counters.show_retry += 1;
            }
            self.hidden = false;
            self.counters.show += 1;
            return Some(Op::Show);
        }
        None
    }

    pub fn record(&mut self, op: Op, step: &'static str, r: Result<(), String>) {
        self.seq += 1;
        let t0 = *self.t0.get_or_insert_with(std::time::Instant::now);
        let (ok, detail) = match r {
            Ok(()) => (true, String::new()),
            Err(e) => {
                self.counters.errors += 1;
                (false, e)
            }
        };
        let ev = Event { seq: self.seq, t_ms: t0.elapsed().as_millis() as u64, op, step, ok, detail };
        if let Some(p) = &self.log {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                use std::io::Write;
                let _ = writeln!(f, "{}", json!({"kind": "memtrim", "event": ev, "counters": self.counters}));
            }
        }
        self.events.push_back(ev);
        while self.events.len() > CAP {
            self.events.pop_front();
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    /// 执行一次操作并逐步记录。异步完成由 `on_done` 回到全局状态记录（测试里直接调用）。
    pub fn run(&mut self, op: Op, b: &dyn Backend, on_done: Box<dyn FnOnce(Result<bool, String>) + Send>) {
        let r = b.set_visible(op == Op::Show);
        let failed = r.is_err();
        self.record(op, "set_visible", r);
        match op {
            Op::Show => {
                // 纠正：失败就保留待恢复标记，下一次窗口事件再试
                self.needs_show = failed;
            }
            Op::Hide => {
                self.counters.suspend_requested += 1;
                match b.try_suspend(on_done) {
                    Ok(()) => self.record(op, "try_suspend", Ok(())),
                    Err((step, e)) => self.record(op, step, Err(e)),
                }
            }
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn suspend_done(&mut self, r: Result<bool, String>) {
        match r {
            Ok(true) => {
                self.counters.suspended += 1;
                self.record(Op::Hide, "suspend_done", Ok(()));
            }
            Ok(false) => {
                // 系统拒绝挂起（例如正在播放）：不是错误，但要如实记下
                self.counters.suspend_rejected += 1;
                self.seq += 1;
                let t0 = *self.t0.get_or_insert_with(std::time::Instant::now);
                let ev = Event {
                    seq: self.seq,
                    t_ms: t0.elapsed().as_millis() as u64,
                    op: Op::Hide,
                    step: "suspend_done",
                    ok: true,
                    detail: "rejected".into(),
                };
                if let Some(p) = &self.log {
                    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                        use std::io::Write;
                        let _ = writeln!(f, "{}", json!({"kind": "memtrim", "event": ev, "counters": self.counters}));
                    }
                }
                self.events.push_back(ev);
                while self.events.len() > CAP {
                    self.events.pop_front();
                }
            }
            Err(e) => self.record(Op::Hide, "suspend_done", Err(e)),
        }
    }

    pub fn status(&self, enabled: bool) -> Value {
        json!({"enabled": enabled, "hidden": self.hidden, "needs_show": self.needs_show, "counters": self.counters, "events": self.events})
    }
}

static M: Mutex<Option<Machine>> = Mutex::new(None);
/// 前端还原检查记录（最近 32 条）
static RESUME: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());

fn with<T>(f: impl FnOnce(&mut Machine) -> T) -> T {
    let mut g = M.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(|| Machine::with_log(std::env::var_os("VM_MEMTRIM_LOG").map(Into::into)));
    f(m)
}

/// 记录前端的还原检查（滚动、选区、声音、进度、草稿、队列与恢复到可交互的耗时）
pub fn report_resume(rec: Value) {
    if let Some(p) = std::env::var_os("VM_MEMTRIM_LOG") {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            use std::io::Write;
            let _ = writeln!(f, "{}", json!({"kind": "resume", "record": rec}));
        }
    }
    let mut g = RESUME.lock().unwrap_or_else(|e| e.into_inner());
    g.push_back(rec);
    while g.len() > 32 {
        g.pop_front();
    }
}

pub fn status() -> Value {
    let mut v = with(|m| m.status(enabled()));
    v["resume"] = json!(RESUME.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect::<Vec<_>>());
    v
}

#[cfg(windows)]
mod win {
    use super::Backend;
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Controller, ICoreWebView2_3};
    use windows_core::Interface;

    pub fn hr(e: &windows_core::Error) -> String {
        format!("0x{:08X} {}", e.code().0, e.message())
    }

    pub struct Wv(pub ICoreWebView2Controller);
    impl Backend for Wv {
        fn set_visible(&self, visible: bool) -> Result<(), String> {
            unsafe { self.0.SetIsVisible(visible) }.map_err(|e| hr(&e))
        }
        fn try_suspend(&self, done: Box<dyn FnOnce(Result<bool, String>) + Send>) -> Result<(), (&'static str, String)> {
            let core = unsafe { self.0.CoreWebView2() }.map_err(|e| ("core", hr(&e)))?;
            let c3 = core.cast::<ICoreWebView2_3>().map_err(|e| ("cast", hr(&e)))?;
            let h = handler(done);
            unsafe { c3.TrySuspend(&h) }.map_err(|e| ("try_suspend", hr(&e)))
        }
    }

    /// TrySuspend 完成回调：错误码与是否挂起都交给 done（不再丢弃）
    pub fn handler(
        done: Box<dyn FnOnce(Result<bool, String>) + Send>,
    ) -> webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2TrySuspendCompletedHandler {
        webview2_com::TrySuspendCompletedHandler::create(Box::new(move |err, ok| {
            done(match err {
                Ok(()) => Ok(ok),
                Err(e) => Err(hr(&e)),
            });
            Ok(())
        }))
    }
}

#[cfg(windows)]
fn dispatch(win: &tauri::WebviewWindow, op: Op) {
    let r = win.with_webview(move |wv| {
        let ctl = wv.controller();
        let b = win::Wv(ctl);
        with(|m| m.run(op, &b, Box::new(|r| with(|m| m.suspend_done(r)))));
    });
    if let Err(e) = r {
        // 派发失败：操作没有执行。显示操作保留待恢复标记，下次窗口事件重试
        with(|m| {
            m.record(op, "dispatch", Err(e.to_string()));
            if op == Op::Show {
                m.needs_show = true;
            }
        });
    }
}

#[cfg(not(windows))]
fn dispatch(_win: &tauri::WebviewWindow, _op: Op) {}

/// 窗口大小或焦点变化时调用：最小化 → 隐藏并挂起；不再最小化 → 恢复可见（失败的恢复会在下一次事件重试）
pub fn on_window_change(win: &tauri::WebviewWindow) {
    let on = enabled();
    let minimized = match win.is_minimized() {
        Ok(m) => m,
        Err(e) => {
            if on {
                with(|m| m.record(Op::Show, "is_minimized", Err(e.to_string())));
            }
            false
        }
    };
    if let Some(op) = with(|m| m.decide(minimized, on)) {
        dispatch(win, op);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex as StdMutex};

    /// 假后端：按脚本注入失败，记下每次调用；异步完成先存起来，由测试决定何时回报
    type Done = Box<dyn FnOnce(Result<bool, String>) + Send>;

    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        fail_show: RefCell<u32>,
        fail_hide: RefCell<bool>,
        fail_cast: RefCell<bool>,
        pending: Arc<StdMutex<Vec<Done>>>,
    }
    impl Backend for Fake {
        fn set_visible(&self, v: bool) -> Result<(), String> {
            self.calls.borrow_mut().push(format!("set_visible({v})"));
            if v && *self.fail_show.borrow() > 0 {
                *self.fail_show.borrow_mut() -= 1;
                return Err("0x80070005 拒绝访问（注入）".into());
            }
            if !v && *self.fail_hide.borrow() {
                return Err("0x8007139F 状态不对（注入）".into());
            }
            Ok(())
        }
        fn try_suspend(&self, done: Box<dyn FnOnce(Result<bool, String>) + Send>) -> Result<(), (&'static str, String)> {
            self.calls.borrow_mut().push("try_suspend".into());
            if *self.fail_cast.borrow() {
                return Err(("cast", "0x80004002 不支持此接口（注入）".into()));
            }
            self.pending.lock().unwrap().push(done);
            Ok(())
        }
    }

    fn step(m: &mut Machine, b: &Fake, minimized: bool, on: bool) -> Option<Op> {
        let op = m.decide(minimized, on)?;
        let sink: Arc<StdMutex<Vec<Result<bool, String>>>> = Default::default();
        let s2 = sink.clone();
        m.run(op, b, Box::new(move |r| s2.lock().unwrap().push(r)));
        Some(op)
    }

    /// 系统回调到达：回调对象收到结果（这里交给假接收端），状态机记录同一结果
    fn finish(m: &mut Machine, b: &Fake, r: Result<bool, String>) {
        let f = b.pending.lock().unwrap().pop().expect("有待完成的挂起");
        f(r.clone());
        m.suspend_done(r);
    }

    #[test]
    fn d_every_call_and_async_result_recorded() {
        let mut m = Machine::default();
        let b = Fake::default();
        assert_eq!(step(&mut m, &b, true, true), Some(Op::Hide));
        finish(&mut m, &b, Ok(true));
        assert_eq!(step(&mut m, &b, false, true), Some(Op::Show));
        assert_eq!(*b.calls.borrow(), vec!["set_visible(false)", "try_suspend", "set_visible(true)"]);
        let steps: Vec<(&str, bool)> = m.events.iter().map(|e| (e.step, e.ok)).collect();
        assert_eq!(steps, vec![("set_visible", true), ("try_suspend", true), ("suspend_done", true), ("set_visible", true)]);
        assert_eq!(m.counters, Counters { hide: 1, show: 1, suspend_requested: 1, suspended: 1, ..Default::default() });
        assert!(!m.hidden && !m.needs_show);
        let s = m.status(true);
        assert_eq!(s["events"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn d_failures_recorded_and_show_retried_on_next_event() {
        let mut m = Machine::default();
        let b = Fake::default();
        *b.fail_hide.borrow_mut() = true;
        *b.fail_show.borrow_mut() = 1;
        step(&mut m, &b, true, true);
        finish(&mut m, &b, Err("0x8000FFFF 意外失败（注入）".into()));
        // 还原：第一次恢复可见失败 → 保留待恢复；下一次窗口事件（例如获得焦点）重试成功
        assert_eq!(step(&mut m, &b, false, true), Some(Op::Show));
        assert!(m.needs_show);
        assert_eq!(step(&mut m, &b, false, true), Some(Op::Show), "失败的恢复在下一次事件重试");
        assert!(!m.needs_show);
        assert_eq!(step(&mut m, &b, false, true), None, "恢复成功后不再重复调用");
        let errs: Vec<(&str, &str)> = m.events.iter().filter(|e| !e.ok).map(|e| (e.step, e.detail.as_str())).collect();
        assert_eq!(errs.len(), 3, "{errs:?}");
        assert!(errs[0].1.contains("0x8007139F") && errs[1].1.contains("0x8000FFFF") && errs[2].1.contains("0x80070005"));
        assert_eq!((m.counters.errors, m.counters.show, m.counters.show_retry), (3, 2, 1));
    }

    #[test]
    fn d_suspend_rejected_and_sync_failure_recorded() {
        let mut m = Machine::default();
        let b = Fake::default();
        step(&mut m, &b, true, true);
        finish(&mut m, &b, Ok(false)); // 播放中：系统拒绝挂起
        step(&mut m, &b, false, true);
        *b.fail_cast.borrow_mut() = true;
        step(&mut m, &b, true, true);
        assert!(b.pending.lock().unwrap().is_empty(), "同步失败不会再有回调");
        let last: Vec<(&str, bool, &str)> = m.events.iter().map(|e| (e.step, e.ok, e.detail.as_str())).collect();
        assert!(last.contains(&("suspend_done", true, "rejected")));
        assert!(last.iter().any(|(s, ok, d)| *s == "cast" && !ok && d.contains("0x80004002")));
        assert_eq!((m.counters.suspend_rejected, m.counters.suspended, m.counters.suspend_requested), (1, 0, 2));
    }

    #[test]
    fn d_rollback_switch_and_rapid_toggle() {
        assert!(enabled_from(None) && enabled_from(Some("1")) && !enabled_from(Some("0")));
        let mut m = Machine::default();
        let b = Fake::default();
        // VM_HIDDEN_SUSPEND=0：不调用任何系统接口、不记录
        for mn in [true, false, true, false] {
            assert_eq!(step(&mut m, &b, mn, false), None);
        }
        assert!(b.calls.borrow().is_empty() && m.events.is_empty());
        // 快速连续：最小化、最小化、还原、还原、最小化、还原 → 严格交替，没有重复调用
        let ops: Vec<Option<Op>> = [true, true, false, false, true, false].iter().map(|&mn| step(&mut m, &b, mn, true)).collect();
        assert_eq!(ops, vec![Some(Op::Hide), None, Some(Op::Show), None, Some(Op::Hide), Some(Op::Show)]);
        assert_eq!(b.calls.borrow().iter().filter(|c| c.starts_with("set_visible")).count(), 4);
    }

    #[test]
    fn d_log_file_and_ring_cap() {
        let p = std::env::temp_dir().join(format!("vm-memtrim-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let mut m = Machine::with_log(Some(p.clone()));
        let b = Fake::default();
        for _ in 0..80 {
            step(&mut m, &b, true, true);
            finish(&mut m, &b, Ok(true));
            step(&mut m, &b, false, true);
        }
        assert_eq!(m.events.len(), CAP, "内存只留最近 {CAP} 条");
        assert_eq!(m.events.back().unwrap().seq, 320, "每轮 4 条：隐藏、请求挂起、挂起完成、恢复可见");
        let lines = std::fs::read_to_string(&p).unwrap();
        assert_eq!(lines.lines().count(), 320, "日志文件逐条追加");
        let v: Value = serde_json::from_str(lines.lines().last().unwrap()).unwrap();
        assert_eq!((v["kind"].as_str(), v["event"]["seq"].as_u64()), (Some("memtrim"), Some(320)));
        let _ = std::fs::remove_file(&p);
    }

    /// Windows 专用：真实的 TrySuspend 完成回调对象把 HRESULT 与是否挂起原样交出（第六轮直接丢弃了这两个值）
    #[cfg(windows)]
    #[test]
    fn d_win_trysuspend_handler_reports_hresult_and_result() {
        use windows_core::HRESULT;
        let got: Arc<StdMutex<Vec<Result<bool, String>>>> = Default::default();
        for (hr, ok) in [(HRESULT(0), true), (HRESULT(0), false), (HRESULT(0x80004005u32 as i32), false)] {
            let g = got.clone();
            let h = win::handler(Box::new(move |r| g.lock().unwrap().push(r)));
            unsafe { h.Invoke(hr, ok) }.unwrap();
        }
        let v = got.lock().unwrap().clone();
        assert_eq!(v[0], Ok(true));
        assert_eq!(v[1], Ok(false));
        assert!(v[2].as_ref().unwrap_err().contains("0x80004005"), "{v:?}");
    }
}
