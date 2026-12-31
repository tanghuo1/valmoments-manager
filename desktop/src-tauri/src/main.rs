// 发布版不弹控制台窗口
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod background;
mod commands;
mod media_proto;
mod memtrim;
mod state;

use serde_json::json;
use state::{AppState, Paths};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Duration;
use tauri::{Emitter, Manager};

/// 数据目录：默认 %APPDATA%\com.valmoments.studio（与旧版 ValMomentsManager 完全隔离）。
/// 环境变量 VM_PROFILE_DIR 指向独立测试资料目录时，数据库、缓存、WebView2 资料都放在那里。
fn resolve_paths(app: &tauri::App) -> Paths {
    let pr = app.path();
    let profile = std::env::var_os("VM_PROFILE_DIR").map(PathBuf::from);
    let data = profile.clone().unwrap_or_else(|| pr.app_data_dir().unwrap_or_else(|_| PathBuf::from(".vm-data")));
    let cache =
        profile.as_ref().map(|p| p.join("cache")).unwrap_or_else(|| pr.app_local_data_dir().unwrap_or_else(|_| data.clone()).join("cache"));
    let docs = profile.as_ref().map(|p| p.join("documents")).unwrap_or_else(|| pr.document_dir().unwrap_or_else(|_| data.clone()));
    let videos = profile.as_ref().map(|p| p.join("videos")).unwrap_or_else(|| pr.video_dir().unwrap_or_else(|_| data.clone()));
    let pics = profile.as_ref().map(|p| p.join("pictures")).unwrap_or_else(|| pr.picture_dir().unwrap_or_else(|_| data.clone()));
    Paths {
        logs: data.join("logs"),
        projects: docs.join("ValMoments Studio").join("工程"),
        exports: videos.join("ValMoments Studio"),
        shots: pics.join("ValMoments Studio"),
        data,
        cache,
    }
}

fn log_line(paths: &Paths, msg: &str) {
    let _ = std::fs::create_dir_all(&paths.logs);
    let f = paths.logs.join("app.log");
    if std::fs::metadata(&f).map(|m| m.len() > 2_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&f, paths.logs.join("app.1.log"));
    }
    use std::io::Write;
    if let Ok(mut h) = std::fs::OpenOptions::new().create(true).append(true).open(&f) {
        let _ = writeln!(h, "{} {}", vm_library::db::now_ms(), msg);
    }
}

fn main() {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol("vmmedia", |ctx, req, responder| {
            let st = ctx.app_handle().state::<Arc<AppState>>().inner().clone();
            std::thread::spawn(move || responder.respond(media_proto::handle_media(&st, &req)));
        })
        .register_asynchronous_uri_scheme_protocol("vmthumb", |ctx, req, responder| {
            let st = ctx.app_handle().state::<Arc<AppState>>().inner().clone();
            std::thread::spawn(move || responder.respond(media_proto::handle_thumb(&st, &req)));
        })
        .setup(move |app| {
            let t0 = std::time::Instant::now();
            let paths = resolve_paths(app);
            for d in [&paths.data, &paths.cache, &paths.logs] {
                let _ = std::fs::create_dir_all(d);
            }
            let conn = vm_library::db::open(&paths.data.join("library.sqlite")).map_err(|e| {
                log_line(&paths, &format!("数据库打开失败 {e}"));
                Box::<dyn std::error::Error>::from(e.to_string())
            })?;
            let (tools, tools_error) = match vm_media::MediaTools::locate() {
                Ok(t) => (Some(t), None),
                Err(e) => (None, Some(e.to_string())),
            };
            let encoders = std::fs::read_to_string(paths.cache.join("encoders.json")).ok().and_then(|s| serde_json::from_str::<vm_media::EncoderReport>(&s).ok());
            let handle = app.handle().clone();
            let h2 = handle.clone();
            let conn_persist = rusqlite::Connection::open(paths.data.join("library.sqlite")).ok().map(Mutex::new);
            let queue = vm_jobs::Queue::new(
                Some(Box::new(move |s: &vm_jobs::JobSnapshot| {
                    if let Some(c) = &conn_persist {
                        let c = c.lock().unwrap();
                        let _ = c.execute(
                            "INSERT INTO jobs(id, kind, state, request_key, request_json, result_json, error_json, progress, created_ms, updated_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                             ON CONFLICT(id) DO UPDATE SET state=excluded.state, result_json=excluded.result_json, error_json=excluded.error_json, progress=excluded.progress, updated_ms=excluded.updated_ms",
                            rusqlite::params![s.id, s.kind, serde_json::to_string(&s.state).unwrap().trim_matches('"'), s.request_key.as_ref().map(|k| format!("{k}#{}", s.id)),
                                serde_json::to_string(&s.request).unwrap(), s.result.as_ref().map(|v| v.to_string()), s.error.as_ref().map(|e| serde_json::to_string(e).unwrap()), s.progress, s.created_ms, s.updated_ms],
                        );
                    }
                })),
                Some(Box::new(move |e: &vm_jobs::JobEvent| {
                    let _ = h2.emit("job", e);
                })),
            );
            // 恢复上次未完成的导出记录（标为中断，可重试）
            let restored: Vec<vm_jobs::JobSnapshot> = {
                let mut s = conn.prepare("SELECT id, kind, state, request_json, created_ms, updated_ms FROM jobs WHERE kind='export' ORDER BY created_ms DESC LIMIT 30")?;
                let v = s.query_map([], |r| {
                    Ok(vm_jobs::JobSnapshot {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        lane: vm_jobs::Lane::Export,
                        state: serde_json::from_value(json!(r.get::<_, String>(2)?)).unwrap_or(vm_jobs::State::Interrupted),
                        progress: 0.0,
                        request: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                        request_key: None,
                        result: None,
                        error: None,
                        retry_of: None,
                        seq: 0,
                        created_ms: r.get(4)?,
                        updated_ms: r.get(5)?,
                    })
                })?.flatten().collect();
                v
            };
            let st = Arc::new(AppState {
                db: Mutex::new(conn),
                index: RwLock::new((0, Arc::new(Vec::new()))),
                index_dirty: AtomicU64::new(0),
                media: RwLock::new(Default::default()),
                media_stats: Mutex::new(Default::default()),
                projects: Mutex::new(Default::default()),
                imports: Mutex::new(Default::default()),
                plans: Mutex::new(Default::default()),
                queue: queue.clone(),
                tools,
                tools_error,
                encoders: Mutex::new(encoders.clone()),
                paths,
                thumb_sem: Arc::new((Mutex::new(0), Condvar::new())),
                playing: AtomicBool::new(false),
                confirms: Mutex::new(Default::default()),
                digest_cancel: std::sync::atomic::AtomicBool::new(false),
                digest_progress: Mutex::new((0, 0)),
            });
            queue.register("scan", vm_jobs::Lane::Background, Arc::new(background::ScanHandler(handle.clone())));
            queue.register("probe", vm_jobs::Lane::Background, Arc::new(background::ProbeHandler(handle.clone())));
            queue.register("export", vm_jobs::Lane::Export, Arc::new(background::ExportHandler(handle.clone())));
            queue.register("proxy", vm_jobs::Lane::Background, Arc::new(background::ProxyHandler(handle.clone())));
            queue.restore(restored);
            // 先读缓存索引，再画窗口；不等全盘扫描、联网或显卡探测
            st.reload_index().ok();
            app.manage(st.clone());
            let mut wb = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
                .title("ValMoments Studio")
                .inner_size(1366.0, 800.0)
                .min_inner_size(640.0, 480.0);
            if std::env::var_os("VM_PROFILE_DIR").is_some() {
                wb = wb.data_directory(st.paths.data.join("webview"));
            }
            wb.build()?;
            log_line(&st.paths, &format!("启动 {} ms，素材 {}", t0.elapsed().as_millis(), st.index().1.len()));
            // 后台：编码器探测（首次）、增量扫描与对局同步、目录监视、周期核对
            let st2 = st.clone();
            let h3 = handle.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(800));
                let has_sources = { st2.db.lock().unwrap().query_row("SELECT count(*) FROM sources", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0 };
                if has_sources {
                    let _ = st2.queue.enqueue("scan", json!({"source_id": null}), Some("scan:startup".into()));
                }
                background::watch_sources(&h3);
                if st2.encoders.lock().unwrap().is_none() {
                    if let Some(t) = &st2.tools {
                        let rep = vm_media::encoders::probe_encoders(t, &st2.paths.cache);
                        let _ = std::fs::write(st2.paths.cache.join("encoders.json"), serde_json::to_string(&rep).unwrap());
                        *st2.encoders.lock().unwrap() = Some(rep);
                    }
                }
            });
            background::start_periodic(handle.clone(), stop2.clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Focused(_)) {
                use tauri::Manager;
                if let Some(w) = window.app_handle().get_webview_window(window.label()) {
                    memtrim::on_window_change(&w);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::list_sources,
            commands::add_source,
            commands::remove_source,
            commands::rescan,
            commands::set_pref,
            commands::rename_account,
            commands::search_clips,
            commands::get_clips,
            commands::open_clip,
            commands::set_playing,
            commands::media_stats,
            commands::resolve_frame,
            commands::capture_frame,
            commands::reveal_path,
            commands::reveal_clip,
            commands::set_annotation,
            commands::set_tags,
            commands::plan_files,
            commands::apply_files,
            commands::find_duplicates,
            commands::storage_stats,
            commands::clear_cache,
            commands::preview_import,
            commands::commit_import,
            commands::new_project,
            commands::get_project,
            commands::apply_edit,
            commands::add_to_project,
            commands::undo_project,
            commands::redo_project,
            commands::save_project,
            commands::save_project_as,
            commands::open_project,
            commands::list_projects,
            commands::close_project,
            commands::resolve_recovery,
            commands::list_recoverable,
            commands::open_autosave,
            commands::reconnect_media,
            commands::reconnect_check_progress,
            commands::cancel_reconnect_check,
            commands::replace_segment,
            commands::reopen_pending,
            commands::draft_template,
            commands::plan_export,
            commands::queue_export,
            commands::list_jobs,
            commands::cancel_job,
            commands::retry_job,
            commands::encoder_report,
            commands::app_info,
            commands::waveform,
            commands::make_proxy,
            commands::bench_config,
            commands::save_bench,
            commands::exit_app,
        ])
        .build(tauri::generate_context!())
        .expect("ValMoments Studio 启动失败")
        .run(move |app, ev| {
            if let tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit = ev {
                stop.store(true, std::sync::atomic::Ordering::SeqCst);
                if let Some(st) = app.try_state::<Arc<AppState>>() {
                    // 取消未完成任务并回收 ffmpeg 子进程，退出不残留
                    st.queue.shutdown(Duration::from_secs(5));
                }
            }
        });
}
