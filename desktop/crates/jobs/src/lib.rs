//! 任务队列：queued → running → validating → committing → succeeded；可取消阶段进入 cancelling → cancelled；
//! 失败 failed；重启时未完成的记为 interrupted。入队用唯一请求键防双击。提交阶段禁止取消。
//! 进度事件每任务每秒最多 10 次，终态立即通知；事件带递增序号。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use vm_core::{codes, AppError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Queued,
    Running,
    Validating,
    Committing,
    Succeeded,
    Cancelling,
    Cancelled,
    Failed,
    Interrupted,
}

impl State {
    pub fn is_terminal(self) -> bool {
        matches!(self, State::Succeeded | State::Cancelled | State::Failed | State::Interrupted)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    /// 导出：同一时间一个
    Export,
    /// 后台媒体任务（探测、封面、代理）：最多两个，播放忙时降级
    Background,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSnapshot {
    pub id: String,
    pub kind: String,
    pub lane: Lane,
    pub state: State,
    pub progress: f32,
    pub request: Value,
    pub request_key: Option<String>,
    pub result: Option<Value>,
    pub error: Option<AppError>,
    pub retry_of: Option<String>,
    pub seq: u64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobEvent {
    pub entity_id: String,
    pub seq: u64,
    pub stage: State,
    pub progress: f32,
    pub error: Option<AppError>,
    pub result: Option<Value>,
}

/// 传给处理器的上下文。
pub struct JobCtx {
    pub id: String,
    pub request: Value,
    cancel: Arc<AtomicBool>,
    q: Arc<Inner>,
}

impl JobCtx {
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
    pub fn progress(&self, p: f32) {
        self.q.update(&self.id, None, Some(p), false);
    }
    pub fn stage(&self, s: State) {
        self.q.update(&self.id, Some(s), None, true);
    }
    /// 进入提交阶段：之后不再接受取消。若此前已请求取消返回 false。
    pub fn enter_commit(&self) -> bool {
        let mut g = self.q.jobs.lock().unwrap();
        let j = g.get_mut(&self.id).unwrap();
        if self.cancel.load(Ordering::SeqCst) {
            return false;
        }
        j.snap.state = State::Committing;
        j.commit_locked = true;
        drop(g);
        self.q.update(&self.id, Some(State::Committing), None, true);
        true
    }
}

pub trait Handler: Send + Sync {
    fn run(&self, ctx: &JobCtx) -> Result<Value, AppError>;
}

pub type Persist = Box<dyn Fn(&JobSnapshot) + Send + Sync>;
pub type Notify = Box<dyn Fn(&JobEvent) + Send + Sync>;

struct Job {
    snap: JobSnapshot,
    cancel: Arc<AtomicBool>,
    commit_locked: bool,
    last_emit: Option<Instant>,
}

struct Inner {
    jobs: Mutex<HashMap<String, Job>>,
    queues: Mutex<HashMap<Lane, VecDeque<String>>>,
    cv: Condvar,
    handlers: Mutex<HashMap<String, (Lane, Arc<dyn Handler>)>>,
    persist: Option<Persist>,
    notify: Option<Notify>,
    seq: AtomicU64,
    shutdown: AtomicBool,
    paused_background: AtomicBool,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl Inner {
    fn update(&self, id: &str, state: Option<State>, progress: Option<f32>, force: bool) {
        let mut g = self.jobs.lock().unwrap();
        let Some(j) = g.get_mut(id) else { return };
        if let Some(s) = state {
            j.snap.state = s;
        }
        if let Some(p) = progress {
            j.snap.progress = p.clamp(0.0, 1.0);
        }
        j.snap.seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        j.snap.updated_ms = now_ms();
        let emit = force || j.snap.state.is_terminal() || j.last_emit.map_or(true, |t| t.elapsed() >= Duration::from_millis(100));
        if !emit {
            return;
        }
        j.last_emit = Some(Instant::now());
        let ev = JobEvent {
            entity_id: id.into(),
            seq: j.snap.seq,
            stage: j.snap.state,
            progress: j.snap.progress,
            error: j.snap.error.clone(),
            result: j.snap.result.clone(),
        };
        let snap = j.snap.clone();
        drop(g);
        if state.is_some() || snap.state.is_terminal() {
            if let Some(p) = &self.persist {
                p(&snap);
            }
        }
        if let Some(n) = &self.notify {
            n(&ev);
        }
    }
}

#[derive(Clone)]
pub struct Queue {
    inner: Arc<Inner>,
}

impl Queue {
    pub fn new(persist: Option<Persist>, notify: Option<Notify>) -> Self {
        let inner = Arc::new(Inner {
            jobs: Mutex::new(HashMap::new()),
            queues: Mutex::new(HashMap::new()),
            cv: Condvar::new(),
            handlers: Mutex::new(HashMap::new()),
            persist,
            notify,
            seq: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            paused_background: AtomicBool::new(false),
        });
        let q = Queue { inner };
        q.spawn_worker(Lane::Export);
        q.spawn_worker(Lane::Background);
        q.spawn_worker(Lane::Background);
        q
    }

    pub fn register(&self, kind: &str, lane: Lane, h: Arc<dyn Handler>) {
        self.inner.handlers.lock().unwrap().insert(kind.into(), (lane, h));
    }

    /// 播放忙时暂停后台任务（已运行的不打断）。
    pub fn set_background_paused(&self, p: bool) {
        self.inner.paused_background.store(p, Ordering::SeqCst);
        self.inner.cv.notify_all();
    }

    /// 恢复上次未完成的任务记录：标为 interrupted（不自动重跑）。
    pub fn restore(&self, snaps: Vec<JobSnapshot>) {
        let mut g = self.inner.jobs.lock().unwrap();
        for mut s in snaps {
            if !s.state.is_terminal() {
                s.state = State::Interrupted;
                s.error = Some(AppError::new("INTERRUPTED", "程序退出时任务未完成，可重试").retryable());
                if let Some(p) = &self.inner.persist {
                    p(&s);
                }
            }
            g.insert(s.id.clone(), Job { snap: s, cancel: Arc::new(AtomicBool::new(false)), commit_locked: false, last_emit: None });
        }
    }

    /// 入队。相同 request_key 且未结束的任务直接返回原 ID（防双击）。
    pub fn enqueue(&self, kind: &str, request: Value, request_key: Option<String>) -> Result<String, AppError> {
        self.enqueue_inner(kind, request, request_key, None)
    }

    fn enqueue_inner(&self, kind: &str, request: Value, request_key: Option<String>, retry_of: Option<String>) -> Result<String, AppError> {
        let lane = self
            .inner
            .handlers
            .lock()
            .unwrap()
            .get(kind)
            .map(|x| x.0)
            .ok_or_else(|| AppError::new(codes::INVALID, format!("未知任务类型 {kind}")))?;
        let mut g = self.inner.jobs.lock().unwrap();
        if let Some(k) = &request_key {
            if let Some(j) = g.values().find(|j| j.snap.request_key.as_deref() == Some(k)) {
                return Ok(j.snap.id.clone());
            }
        }
        static N: AtomicU64 = AtomicU64::new(0);
        let id = format!("j{:x}{:x}", now_ms(), N.fetch_add(1, Ordering::SeqCst));
        let snap = JobSnapshot {
            id: id.clone(),
            kind: kind.into(),
            lane,
            state: State::Queued,
            progress: 0.0,
            request,
            request_key,
            result: None,
            error: None,
            retry_of,
            seq: self.inner.seq.fetch_add(1, Ordering::SeqCst) + 1,
            created_ms: now_ms(),
            updated_ms: now_ms(),
        };
        if let Some(p) = &self.inner.persist {
            p(&snap);
        }
        g.insert(id.clone(), Job { snap, cancel: Arc::new(AtomicBool::new(false)), commit_locked: false, last_emit: None });
        drop(g);
        self.inner.queues.lock().unwrap().entry(lane).or_default().push_back(id.clone());
        self.inner.cv.notify_all();
        self.inner.update(&id, None, None, true);
        Ok(id)
    }

    pub fn cancel(&self, id: &str) -> Result<JobSnapshot, AppError> {
        let mut g = self.inner.jobs.lock().unwrap();
        let j = g.get_mut(id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "任务不存在"))?;
        if j.snap.state.is_terminal() {
            return Ok(j.snap.clone());
        }
        if j.commit_locked {
            return Err(AppError::new(codes::INVALID, "正在保存成片，无法取消").entity(id));
        }
        j.cancel.store(true, Ordering::SeqCst);
        let queued = j.snap.state == State::Queued;
        drop(g);
        if queued {
            for q in self.inner.queues.lock().unwrap().values_mut() {
                q.retain(|x| x != id);
            }
            self.set_terminal(id, State::Cancelled, None, Some(AppError::new(codes::CANCELLED, "已取消")));
        } else {
            self.inner.update(id, Some(State::Cancelling), None, true);
        }
        Ok(self.get(id).unwrap())
    }

    /// 重试：沿用旧参数，生成新任务（处理器负责重验输入和输出）。
    pub fn retry(&self, id: &str) -> Result<String, AppError> {
        let s = self.get(id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "任务不存在"))?;
        if !matches!(s.state, State::Failed | State::Cancelled | State::Interrupted) {
            return Err(AppError::new(codes::INVALID, "只有失败、取消或中断的任务可以重试"));
        }
        self.enqueue_inner(&s.kind, s.request.clone(), None, Some(s.id))
    }

    pub fn get(&self, id: &str) -> Option<JobSnapshot> {
        self.inner.jobs.lock().unwrap().get(id).map(|j| j.snap.clone())
    }

    pub fn list(&self) -> Vec<JobSnapshot> {
        let mut v: Vec<JobSnapshot> = self.inner.jobs.lock().unwrap().values().map(|j| j.snap.clone()).collect();
        v.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(b.id.cmp(&a.id)));
        v
    }

    pub fn active_count(&self) -> usize {
        self.inner.jobs.lock().unwrap().values().filter(|j| !j.snap.state.is_terminal()).count()
    }

    /// 关闭：取消全部未完成任务并等待（最多 timeout），保证退出不残留子进程。
    pub fn shutdown(&self, timeout: Duration) {
        let ids: Vec<String> = self.list().into_iter().filter(|s| !s.state.is_terminal()).map(|s| s.id).collect();
        for id in ids {
            let _ = self.cancel(&id);
        }
        let t0 = Instant::now();
        while self.active_count() > 0 && t0.elapsed() < timeout {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.inner.shutdown.store(true, Ordering::SeqCst);
        self.inner.cv.notify_all();
    }

    fn set_terminal(&self, id: &str, s: State, result: Option<Value>, err: Option<AppError>) {
        {
            let mut g = self.inner.jobs.lock().unwrap();
            if let Some(j) = g.get_mut(id) {
                j.snap.result = result;
                j.snap.error = err;
                if s == State::Succeeded {
                    j.snap.progress = 1.0;
                }
            }
        }
        self.inner.update(id, Some(s), None, true);
    }

    fn spawn_worker(&self, lane: Lane) {
        let q = self.clone();
        std::thread::Builder::new()
            .name(format!("vm-job-{lane:?}"))
            .spawn(move || loop {
                let id = {
                    let mut qs = q.inner.queues.lock().unwrap();
                    loop {
                        if q.inner.shutdown.load(Ordering::SeqCst) {
                            return;
                        }
                        let paused = lane == Lane::Background && q.inner.paused_background.load(Ordering::SeqCst);
                        if !paused {
                            if let Some(id) = qs.get_mut(&lane).and_then(|d| d.pop_front()) {
                                break id;
                            }
                        }
                        qs = q.inner.cv.wait_timeout(qs, Duration::from_millis(500)).unwrap().0;
                    }
                };
                let (kind, request, cancel) = {
                    let g = q.inner.jobs.lock().unwrap();
                    let Some(j) = g.get(&id) else { continue };
                    if j.snap.state != State::Queued {
                        continue;
                    }
                    (j.snap.kind.clone(), j.snap.request.clone(), j.cancel.clone())
                };
                let h = q.inner.handlers.lock().unwrap().get(&kind).map(|x| x.1.clone());
                let Some(h) = h else { continue };
                q.inner.update(&id, Some(State::Running), Some(0.0), true);
                let ctx = JobCtx { id: id.clone(), request, cancel: cancel.clone(), q: q.inner.clone() };
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.run(&ctx)));
                match r {
                    Ok(Ok(v)) => q.set_terminal(&id, State::Succeeded, Some(v), None),
                    Ok(Err(e)) if e.code == codes::CANCELLED || cancel.load(Ordering::SeqCst) && e.code != "COMMITTED" => {
                        q.set_terminal(&id, State::Cancelled, None, Some(AppError::new(codes::CANCELLED, "已取消")))
                    }
                    Ok(Err(e)) => q.set_terminal(&id, State::Failed, None, Some(e)),
                    Err(_) => q.set_terminal(&id, State::Failed, None, Some(AppError::new("INTERNAL", "任务内部错误").retryable())),
                }
            })
            .expect("spawn worker");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Slow;
    impl Handler for Slow {
        fn run(&self, ctx: &JobCtx) -> Result<Value, AppError> {
            for i in 0..50 {
                if ctx.is_cancelled() {
                    return Err(AppError::new(codes::CANCELLED, "x"));
                }
                ctx.progress(i as f32 / 50.0);
                std::thread::sleep(Duration::from_millis(10));
            }
            ctx.stage(State::Validating);
            if !ctx.enter_commit() {
                return Err(AppError::new(codes::CANCELLED, "x"));
            }
            Ok(serde_json::json!({"ok": ctx.request["n"]}))
        }
    }
    struct Fail;
    impl Handler for Fail {
        fn run(&self, _: &JobCtx) -> Result<Value, AppError> {
            Err(AppError::new(codes::DISK_FULL, "盘满").retryable())
        }
    }

    fn wait(q: &Queue, id: &str) -> JobSnapshot {
        for _ in 0..500 {
            let s = q.get(id).unwrap();
            if s.state.is_terminal() {
                return s;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("超时");
    }

    #[test]
    fn lifecycle() {
        let events = Arc::new(Mutex::new(Vec::<JobEvent>::new()));
        let e2 = events.clone();
        let q = Queue::new(None, Some(Box::new(move |e| e2.lock().unwrap().push(e.clone()))));
        q.register("slow", Lane::Export, Arc::new(Slow));
        q.register("fail", Lane::Export, Arc::new(Fail));
        // 双击：同 request_key 只一项
        let a = q.enqueue("slow", serde_json::json!({"n": 1}), Some("req-1".into())).unwrap();
        let a2 = q.enqueue("slow", serde_json::json!({"n": 1}), Some("req-1".into())).unwrap();
        assert_eq!(a, a2);
        let s = wait(&q, &a);
        assert_eq!(s.state, State::Succeeded);
        // 取消（运行中）→ 无迟到成功
        let b = q.enqueue("slow", serde_json::json!({"n": 2}), None).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        q.cancel(&b).unwrap();
        let s = wait(&q, &b);
        assert_eq!(s.state, State::Cancelled);
        assert!(s.result.is_none());
        // 失败 → 重试生成新任务
        let c = q.enqueue("fail", Value::Null, None).unwrap();
        let s = wait(&q, &c);
        assert_eq!(s.state, State::Failed);
        assert_eq!(s.error.unwrap().code, codes::DISK_FULL);
        let c2 = q.retry(&c).unwrap();
        assert_ne!(c, c2);
        assert_eq!(q.get(&c2).unwrap().retry_of.as_deref(), Some(c.as_str()));
        wait(&q, &c2);
        // 事件序号递增；进度节流
        let ev = events.lock().unwrap();
        let seqs: Vec<u64> = ev.iter().filter(|e| e.entity_id == a).map(|e| e.seq).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
        assert!(seqs.len() < 30, "进度事件应节流，实际 {}", seqs.len());
        drop(ev);
        // 重启恢复
        let q2 = Queue::new(None, None);
        let mut snap = q.get(&a).unwrap();
        snap.state = State::Running;
        q2.restore(vec![snap]);
        assert_eq!(q2.get(&a).unwrap().state, State::Interrupted);
        q.shutdown(Duration::from_secs(2));
    }
}
