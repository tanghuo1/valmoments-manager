//! 后台：任务处理器（扫描、探测、导出）、目录监视、对局来源周期核对。都不阻塞首屏。

use crate::state::AppState;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{Emitter, Manager};
use vm_core::{codes, AppError};
use vm_jobs::{Handler, JobCtx, State};
use vm_library::{aclos, clips, matchsync, scan};

pub fn emit_library(app: &tauri::AppHandle, st: &AppState) {
    let (v, idx) = st.index();
    let _ = app.emit("library", json!({"index_version": v, "count": idx.len()}));
}

fn state(app: &tauri::AppHandle) -> Arc<AppState> {
    app.state::<Arc<AppState>>().inner().clone()
}

// ------------------------------------------------------------------ 扫描 + 对局同步

pub struct ScanHandler(pub tauri::AppHandle);

pub fn sync_match_source(st: &AppState) -> Value {
    let dirs = aclos::default_dirs();
    let res = aclos::poll(&dirs);
    let c = st.db.lock().unwrap();
    let prev = matchsync::cursor(&c, aclos::SOURCE);
    if dirs.is_empty() || (res.records.is_empty() && !res.errors.is_empty()) {
        let err = res.errors.first().cloned().unwrap_or_else(|| "无可用来源".into());
        let _ = matchsync::record_source_error(&c, aclos::SOURCE, &err);
        return json!({"ok": false, "error": err});
    }
    // 游标没变 → 只重试待匹配（新文件可能刚到）
    if prev.as_deref() == Some(res.cursor.as_str()) {
        let _ = matchsync::reconcile(&c);
        return json!({"ok": true, "unchanged": true});
    }
    match matchsync::ingest(&c, aclos::SOURCE, &res.cursor, &res.records, None) {
        Ok(s) => json!({"ok": true, "stats": s, "errors": res.errors, "files": res.files}),
        Err(e) => {
            let _ = matchsync::record_source_error(&c, aclos::SOURCE, &e);
            json!({"ok": false, "error": e})
        }
    }
}

impl Handler for ScanHandler {
    fn run(&self, ctx: &JobCtx) -> Result<Value, AppError> {
        let st = state(&self.0);
        let only = ctx.request["source_id"].as_str().map(String::from);
        let ids: Vec<(String, String, String)> = {
            let c = st.db.lock().unwrap();
            let mut s = c.prepare("SELECT id, kind, root FROM sources").map_err(crate::state::db_err)?;
            let v = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(crate::state::db_err)?.flatten().collect();
            v
        };
        let mut stats = Vec::new();
        let flag = ctx.cancel_flag();
        let total = ids.len().max(1);
        for (i, (id, kind, root)) in ids.into_iter().enumerate() {
            if only.as_ref().is_some_and(|o| o != &id) {
                continue;
            }
            if ctx.is_cancelled() {
                return Err(AppError::new(codes::CANCELLED, "已取消"));
            }
            let c = st.db.lock().unwrap();
            if kind == "replay_dir" {
                let _ = clips::scan_replays(&c, Path::new(&root));
            } else {
                // 扫描期间持有写锁，但目录枚举在 scan_source 内部逐项进行（短事务）
                match scan::scan_source(&c, &id, &flag) {
                    Ok(s) => stats.push(serde_json::to_value(s).unwrap()),
                    Err(e) => stats.push(json!({"source_id": id, "error": e.to_string()})),
                }
            }
            drop(c);
            ctx.progress((i + 1) as f32 / total as f32 * 0.8);
        }
        for d in aclos::default_replay_dirs() {
            let c = st.db.lock().unwrap();
            let _ = clips::scan_replays(&c, &d);
        }
        let m = sync_match_source(&st);
        {
            let c = st.db.lock().unwrap();
            let _ = scan::recheck_recording(&c);
        }
        st.reload_index()?;
        emit_library(&self.0, &st);
        let _ = st.queue.enqueue("probe", json!({}), Some(format!("probe:{}", vm_library::db::now_ms() / 5000)));
        Ok(json!({"sources": stats, "match_source": m}))
    }
}

// ------------------------------------------------------------------ 探测（后台，可见区优先由前端打开触发）

pub struct ProbeHandler(pub tauri::AppHandle);

impl Handler for ProbeHandler {
    fn run(&self, ctx: &JobCtx) -> Result<Value, AppError> {
        let st = state(&self.0);
        let Ok(tools) = st.tools() else { return Ok(json!({"skipped": "no tools"})) };
        let tools = tools.clone();
        let mut done = 0;
        loop {
            let batch = {
                let c = st.db.lock().unwrap();
                clips::needing_probe(&c, 20).map_err(crate::state::db_err)?
            };
            if batch.is_empty() {
                break;
            }
            for (id, path, ver) in batch {
                if ctx.is_cancelled() {
                    return Err(AppError::new(codes::CANCELLED, "已取消"));
                }
                while st.playing.load(Ordering::SeqCst) && !ctx.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(200)); // 播放忙时让路
                }
                match vm_media::probe(&tools, Path::new(&path)) {
                    Ok(p) => {
                        let dur = p.video.time_base.mul_int(p.video.duration_pts).map(|r| (r.to_f64() * 1000.0) as i64).unwrap_or(0);
                        let c = st.db.lock().unwrap();
                        let _ = clips::store_probe(
                            &c,
                            &id,
                            ver,
                            &serde_json::to_string(&p).unwrap(),
                            dur,
                            p.video.width as i64,
                            p.video.height as i64,
                            (p.fps().num, p.fps().den),
                            &p.video.codec,
                        );
                    }
                    Err(e) => {
                        let status = match e {
                            vm_media::probe::ProbeError::Growing => "recording",
                            vm_media::probe::ProbeError::Unsupported(_) | vm_media::probe::ProbeError::NoVideo => "unsupported",
                            _ => "probe_failed",
                        };
                        let c = st.db.lock().unwrap();
                        let _ = clips::mark_probe_failed(&c, &id, ver, status, &e.to_string());
                    }
                }
                done += 1;
                if done % 20 == 0 {
                    let _ = st.reload_index();
                    emit_library(&self.0, &st);
                }
            }
        }
        st.reload_index()?;
        emit_library(&self.0, &st);
        Ok(json!({"probed": done}))
    }
}

// ------------------------------------------------------------------ 导出

pub struct ExportHandler(pub tauri::AppHandle);

impl Handler for ExportHandler {
    fn run(&self, ctx: &JobCtx) -> Result<Value, AppError> {
        let st = state(&self.0);
        run_export_job(&st, ctx)
    }
}

/// 测试接缝（只在 cfg(test) 编译）：模拟目标盘剩余空间，验证工作线程的盘满分支；产品构建恒为 None。
#[cfg(test)]
pub static TEST_FREE_SPACE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
fn test_free_space() -> Option<u64> {
    match TEST_FREE_SPACE.load(Ordering::SeqCst) {
        0 => None,
        v => Some(v),
    }
}
#[cfg(not(test))]
fn test_free_space() -> Option<u64> {
    None
}

/// 导出任务本体（工作线程里执行；命令层测试直接调用同一函数）。
/// 结果记录 job_id、project_id、revision、源身份、编码参数、耗时与成片校验，供导出链路追溯（第七轮 C）。
pub fn run_export_job(st: &AppState, ctx: &JobCtx) -> Result<Value, AppError> {
    {
        let tools = st.tools()?.clone();
        // 后台开始读之前再校验一次来源记录：旧任务、字段缺失/损坏/不完整一律阻断（不退回只查文件存在）
        let (plan, guards) =
            vm_library::identity::validate_export_request(&ctx.request).map_err(|e| AppError::new("RETRY_BLOCKED", e.message()))?;
        let enc: vm_media::Encoder =
            serde_json::from_value(ctx.request["encoder"].clone()).map_err(|e| AppError::new(codes::INVALID, e.to_string()))?;
        let out_dir = ctx.request["out_dir"].as_str().unwrap_or("").to_string();
        let name = ctx.request["name"].as_str().unwrap_or("集锦").to_string();
        // 重验输入：源文件仍在
        for s in &plan.segments {
            if !Path::new(&s.path).is_file() {
                return Err(AppError::new(codes::SOURCE_OFFLINE, format!("源文件不可用：{}", vm_library::paths::file_name(&s.path)))
                    .entity(s.segment_id.clone())
                    .retryable());
            }
        }
        // 源文件身份：开始读取前固定（Windows 拒绝其他程序改写/替换），并在开始读、编码结束、发布前逐次核对。
        let _pin = vm_library::identity::pin(&guards).map_err(|(mid, e)| {
            AppError::new(codes::OUTPUT_CHANGED, format!("无法固定源文件（{e}），为避免导出被替换的内容已停止")).entity(mid)
        })?;
        let guard_fn = |pt: vm_media::export::GuardPoint| -> Result<(), AppError> {
            vm_library::identity::check_all(&guards).map_err(|(mid, e)| {
                AppError::new(
                    if matches!(e, vm_library::identity::Mismatch::Offline) { codes::SOURCE_OFFLINE } else { codes::OUTPUT_CHANGED },
                    format!("{}（{:?}）", e.message(&mid), pt),
                )
                .entity(mid)
            })
        };
        {
            let c = st.db.lock().unwrap();
            let tmp = vm_media::export::temp_path(Path::new(&out_dir), &ctx.id);
            let _ = scan::register_output(&c, &tmp.to_string_lossy(), "temp", Some(&ctx.id));
        }
        let req = vm_media::ExportRequest {
            plan: &plan,
            encoder: enc,
            out_dir: Path::new(&out_dir),
            base_name: &name,
            job_id: &ctx.id,
            free_space_override: test_free_space(),
            guard: Some(&guard_fn),
        };
        let mut committed = false;
        let r = vm_media::run_export(&tools, &req, ctx.cancel_flag(), |ph, p| match ph {
            vm_media::Phase::Running => ctx.progress(p),
            vm_media::Phase::Validating => ctx.stage(State::Validating),
            vm_media::Phase::Committing => {
                committed = ctx.enter_commit();
            }
        });
        let _ = committed;
        let out = r?;
        {
            let c = st.db.lock().unwrap();
            let _ = scan::register_output(&c, &out.output.to_string_lossy(), "export", Some(&ctx.id));
        }
        let args = vm_media::compile::export_args(&plan, &enc, &vm_media::export::temp_path(Path::new(&out_dir), &ctx.id));
        let bytes = std::fs::metadata(&out.output).map(|m| m.len()).unwrap_or(0);
        Ok(json!({"output": out.output, "encoder": out.encoder, "millis": out.millis, "verify": out.verify,
            "trace": {"job_id": ctx.id, "project_id": ctx.request["trace"]["project_id"], "revision": ctx.request["trace"]["revision"],
                "plan_id": ctx.request["trace"]["plan_id"], "plan_fingerprint": plan.fingerprint(), "sources": guards, "encode_args": args,
                "total_frames": plan.total_frames, "output_bytes": bytes}}))
    }
}

// ------------------------------------------------------------------ 目录监视（合并通知，2 秒静默后增量扫描）

static WATCHER: OnceLock<Mutex<Option<notify::RecommendedWatcher>>> = OnceLock::new();

pub fn watch_sources(app: &tauri::AppHandle) {
    use notify::{RecursiveMode, Watcher};
    let st = state(app);
    let roots: Vec<String> = {
        let c = st.db.lock().unwrap();
        let mut s = match c.prepare("SELECT root FROM sources WHERE kind='clip_dir'") {
            Ok(s) => s,
            Err(_) => return,
        };
        let v = s.query_map([], |r| r.get(0)).map(|it| it.flatten().collect()).unwrap_or_default();
        v
    };
    let pending = Arc::new(AtomicBool::new(false));
    let app2 = app.clone();
    let p2 = pending.clone();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            let interesting = ev.paths.iter().any(|p| {
                scan::is_video(p)
                    && !vm_library::is_internal_name(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            });
            if interesting && !p2.swap(true, Ordering::SeqCst) {
                let app3 = app2.clone();
                let p3 = p2.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(2));
                    p3.store(false, Ordering::SeqCst);
                    let st = state(&app3);
                    let _ = st.queue.enqueue(
                        "scan",
                        json!({"source_id": null}),
                        Some(format!("scan:watch:{}", vm_library::db::now_ms() / 2000)),
                    );
                });
            }
        }
    });
    let Ok(mut w) = watcher else { return };
    for r in roots {
        let _ = w.watch(Path::new(&r), RecursiveMode::Recursive);
    }
    let cell = WATCHER.get_or_init(|| Mutex::new(None));
    *cell.lock().unwrap() = Some(w);
}

/// 周期核对：通知丢失时兜底（每 60 秒对局来源 + 录制中复核；每 10 分钟全量增量扫描）。
pub fn start_periodic(app: tauri::AppHandle, stop: Arc<AtomicBool>) {
    std::thread::Builder::new()
        .name("vm-periodic".into())
        .spawn(move || {
            let mut tick = 0u64;
            while !stop.load(Ordering::SeqCst) {
                for _ in 0..60 {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
                tick += 1;
                let st = state(&app);
                let recording = {
                    let c = st.db.lock().unwrap();
                    scan::recheck_recording(&c).unwrap_or(0)
                };
                let r = sync_match_source(&st);
                let changed = r["stats"]["applied"].as_u64().unwrap_or(0) > 0 || recording > 0;
                if changed {
                    let _ = st.reload_index();
                    emit_library(&app, &st);
                    let _ = st.queue.enqueue("probe", json!({}), Some(format!("probe:{}", vm_library::db::now_ms() / 5000)));
                }
                if tick % 10 == 0 {
                    let _ = st.queue.enqueue("scan", json!({"source_id": null}), Some(format!("scan:periodic:{tick}")));
                }
            }
        })
        .ok();
}

// ------------------------------------------------------------------ 预览代理（后台，可取消，配额 2 GiB，失效即重建）

pub struct ProxyHandler(pub tauri::AppHandle);

impl Handler for ProxyHandler {
    fn run(&self, ctx: &JobCtx) -> Result<Value, AppError> {
        let st = state(&self.0);
        let tools = st.tools()?.clone();
        let clip_id = ctx.request["clip_id"].as_str().unwrap_or("").to_string();
        let info = {
            let c = st.db.lock().unwrap();
            clips::get(&c, &clip_id).map_err(crate::state::db_err)?
        }
        .ok_or_else(|| AppError::new(codes::NOT_FOUND, "素材不存在"))?;
        let key = crate::commands::proxy_key(&clip_id, info.media_version);
        let out = st.paths.cache.join("proxy").join(format!("{:016x}.mp4", scan::fxhash(&key)));
        std::fs::create_dir_all(out.parent().unwrap()).map_err(|e| AppError::new(codes::IO, e.to_string()))?;
        let tmp = out.with_extension("part.mp4");
        let mut cmd = vm_media::tools::quiet(std::process::Command::new(&tools.ffmpeg));
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&info.path)
            .args([
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-vf",
                "scale=-2:720",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "23",
                "-g",
                "30",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-movflags",
                "+faststart",
            ])
            .arg(&tmp);
        let mut child = cmd.spawn().map_err(|e| AppError::new(codes::IO, e.to_string()))?;
        loop {
            if ctx.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&tmp);
                return Err(AppError::new(codes::CANCELLED, "已取消"));
            }
            match child.try_wait() {
                Ok(Some(s)) if s.success() => break,
                Ok(Some(_)) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(AppError::new(codes::UNSUPPORTED_STREAM, "生成预览代理失败").retryable());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(AppError::new(codes::IO, e.to_string())),
            }
        }
        std::fs::rename(&tmp, &out).map_err(|e| AppError::new(codes::IO, e.to_string()))?;
        let bytes = std::fs::metadata(&out).map(|m| m.len() as i64).unwrap_or(0);
        let c = st.db.lock().unwrap();
        let _ = clips::touch_cache(&c, &key, "proxy", &out.to_string_lossy(), bytes, Some(&clip_id));
        let _ = scan::register_output(&c, &out.to_string_lossy(), "proxy", Some(&ctx.id));
        let _ = clips::evict(&c, "proxy", 2 * 1024 * 1024 * 1024, &[key]);
        Ok(json!({"clip_id": clip_id, "bytes": bytes}))
    }
}
