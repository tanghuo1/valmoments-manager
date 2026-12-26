//! IPC 命令（下划线命名）。组件只调这些命令；文件一律用 Rust 端登记的素材 ID 访问。

use crate::state::{db_err, invalid, AppState, MediaEntry, ProjectSlot, St};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vm_core::canvas::{default_canvas, AspectPreset, Canvas, Fit};
use vm_core::edit::{Edit, EditResult, EditSession};
use vm_core::frame::Step;
use vm_core::project::{OutputSpec, ProjectV1, Provenance, Segment, Transition};
use vm_core::{codes, AppError, Rational, RenderPlan};
use vm_library::{annotate, clips, db, fileops, legacy, scan, search};
use vm_media::probe::Probe;

type R<T> = Result<T, AppError>;

fn now_ms() -> i64 {
    db::now_ms()
}

// ------------------------------------------------------------------ 启动与来源

#[derive(Serialize)]
pub struct Bootstrap {
    pub version: String,
    pub prefs: std::collections::BTreeMap<String, String>,
    pub sources: Vec<Value>,
    pub index_version: u64,
    pub clip_count: usize,
    pub unfinished_jobs: Vec<vm_jobs::JobSnapshot>,
    pub legacy_config: Option<String>,
    pub suggested_dirs: Vec<String>,
    pub tools_ok: bool,
    pub tools_error: Option<String>,
    pub templates: Vec<vm_core::TemplateV1>,
}

#[tauri::command]
pub fn bootstrap(st: St) -> R<Bootstrap> {
    let (ver, idx) = st.index();
    let c = st.db.lock().unwrap();
    let mut prefs = std::collections::BTreeMap::new();
    {
        let mut s = c.prepare("SELECT key, value FROM prefs").map_err(db_err)?;
        for r in s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db_err)?.flatten() {
            prefs.insert(r.0, r.1);
        }
    }
    let sources = list_sources_inner(&c)?;
    drop(c);
    let legacy_config = legacy::legacy_config_path().filter(|p| p.is_file()).map(|p| p.to_string_lossy().to_string());
    let suggested_dirs = vm_library::aclos::default_clip_dirs().into_iter().map(|p| p.to_string_lossy().to_string()).collect();
    Ok(Bootstrap {
        version: env!("CARGO_PKG_VERSION").into(),
        prefs,
        sources,
        index_version: ver,
        clip_count: idx.len(),
        unfinished_jobs: st.queue.list().into_iter().filter(|j| !j.state.is_terminal() || j.state == vm_jobs::State::Interrupted).collect(),
        legacy_config,
        suggested_dirs,
        tools_ok: st.tools.is_some(),
        tools_error: st.tools_error.clone(),
        templates: vm_core::template::builtin_templates(),
    })
}

fn list_sources_inner(c: &rusqlite::Connection) -> R<Vec<Value>> {
    let mut s = c
        .prepare("SELECT s.id, s.kind, s.root, s.origin, s.online, s.last_ok_ms, s.last_error, (SELECT count(*) FROM clips WHERE source_id=s.id) FROM sources s ORDER BY s.root")
        .map_err(db_err)?;
    let v = s
        .query_map([], |r| {
            Ok(json!({"id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "root": r.get::<_, String>(2)?, "origin": r.get::<_, String>(3)?,
                "online": r.get::<_, i64>(4)? != 0, "last_ok_ms": r.get::<_, Option<i64>>(5)?, "last_error": r.get::<_, Option<String>>(6)?, "clips": r.get::<_, i64>(7)?}))
        })
        .map_err(db_err)?
        .flatten()
        .collect();
    let mut cur = c.prepare("SELECT source, cursor, last_ok_ms, last_error, last_error_ms FROM source_cursors").map_err(db_err)?;
    let mut out: Vec<Value> = v;
    for r in cur
        .query_map([], |r| Ok(json!({"id": format!("match:{}", r.get::<_, String>(0)?), "kind": "match_source", "root": r.get::<_, String>(0)?,
            "last_ok_ms": r.get::<_, Option<i64>>(2)?, "last_error": r.get::<_, Option<String>>(3)?, "last_error_ms": r.get::<_, Option<i64>>(4)?})))
        .map_err(db_err)?
        .flatten()
    {
        out.push(r);
    }
    Ok(out)
}

#[tauri::command]
pub fn list_sources(st: St) -> R<Vec<Value>> {
    let c = st.db.lock().unwrap();
    list_sources_inner(&c)
}

#[tauri::command]
pub fn add_source(st: St, app: tauri::AppHandle, path: String, kind: Option<String>) -> R<String> {
    if !Path::new(&path).is_dir() {
        return Err(invalid("请选择一个存在的文件夹"));
    }
    let id = {
        let c = st.db.lock().unwrap();
        scan::add_source(&c, &path, kind.as_deref().unwrap_or("clip_dir"), "manual").map_err(db_err)?
    };
    crate::background::watch_sources(&app);
    st.queue.enqueue("scan", json!({"source_id": id}), Some(format!("scan:{id}:{}", now_ms() / 1000))).map(|_| id)
}

#[tauri::command]
pub fn remove_source(st: St, app: tauri::AppHandle, id: String) -> R<()> {
    {
        let c = st.db.lock().unwrap();
        // 只移除来源登记；素材记录、收藏和工程不删（标记离线可随时重新添加）
        c.execute("UPDATE clips SET source_id=NULL, status='offline', offline_reason='来源已移除' WHERE source_id=?1", params![id])
            .map_err(db_err)?;
        c.execute("DELETE FROM sources WHERE id=?1", params![id]).map_err(db_err)?;
    }
    st.reload_index()?;
    crate::background::emit_library(&app, &st);
    crate::background::watch_sources(&app);
    Ok(())
}

#[tauri::command]
pub fn rescan(st: St, source_id: Option<String>) -> R<String> {
    st.queue.enqueue("scan", json!({"source_id": source_id}), Some(format!("scan:{:?}:{}", source_id, now_ms() / 2000)))
}

#[tauri::command]
pub fn set_pref(st: St, key: String, value: String) -> R<()> {
    let c = st.db.lock().unwrap();
    db::set_pref(&c, &key, &value).map_err(db_err)
}

#[tauri::command]
pub fn rename_account(st: St, app: tauri::AppHandle, account_id: String, alias: String) -> R<()> {
    {
        let c = st.db.lock().unwrap();
        vm_library::matchsync::rename_account(&c, &account_id, alias.trim()).map_err(db_err)?;
    }
    st.reload_index()?;
    crate::background::emit_library(&app, &st);
    Ok(())
}

// ------------------------------------------------------------------ 检索

#[tauri::command]
pub fn search_clips(st: St, query: search::Query, selected: Option<Vec<String>>) -> R<search::SearchResult> {
    let (ver, idx) = st.index();
    Ok(search::search(&idx, ver, &query, &selected.unwrap_or_default()))
}

#[tauri::command]
pub fn get_clips(st: St, ids: Vec<String>) -> R<Vec<search::ClipSummary>> {
    let (_, idx) = st.index();
    Ok(ids.iter().filter_map(|id| idx.iter().find(|c| &c.id == id).cloned()).collect())
}

// ------------------------------------------------------------------ 播放

/// 确保素材已探测（缓存在库里）；返回探测结果与当前媒体版本。
pub fn ensure_probe(st: &AppState, clip_id: &str) -> R<(Probe, clips::ClipFile)> {
    let info = {
        let c = st.db.lock().unwrap();
        clips::get(&c, clip_id).map_err(db_err)?
    }
    .ok_or_else(|| AppError::new(codes::NOT_FOUND, "素材不存在").entity(clip_id))?;
    if !Path::new(&info.path).is_file() {
        return Err(AppError::new(codes::SOURCE_OFFLINE, "原片不在原位置（外接盘未连接或已移动）").entity(clip_id));
    }
    if let Some(p) = info.probe_json.as_deref().and_then(|j| serde_json::from_str::<Probe>(j).ok()) {
        return Ok((p, info));
    }
    let tools = st.tools()?;
    let p = vm_media::probe(tools, Path::new(&info.path)).map_err(|e| {
        let c = st.db.lock().unwrap();
        let status = if matches!(e, vm_media::probe::ProbeError::Growing) { "recording" } else { "probe_failed" };
        let _ = clips::mark_probe_failed(&c, clip_id, info.media_version, status, &e.to_string());
        AppError::new(e.code(), e.to_string()).entity(clip_id).retryable()
    })?;
    let dur_ms = p.video.time_base.mul_int(p.video.duration_pts).map(|r| (r.to_f64() * 1000.0) as i64).unwrap_or(0);
    {
        let c = st.db.lock().unwrap();
        clips::store_probe(
            &c,
            clip_id,
            info.media_version,
            &serde_json::to_string(&p).unwrap(),
            dur_ms,
            p.video.width as i64,
            p.video.height as i64,
            (p.fps().num, p.fps().den),
            &p.video.codec,
        )
        .map_err(db_err)?;
    }
    Ok((p, info))
}

#[derive(Serialize)]
pub struct OpenClip {
    pub clip_id: String,
    pub seq: u64,
    pub url: String,
    pub media_version: i64,
    pub probe: Probe,
    pub dar: Rational,
    pub direct_play: bool,
    pub has_proxy: bool,
    pub note: Option<String>,
}

#[tauri::command]
pub fn open_clip(st: St, clip_id: String, seq: u64, use_proxy: Option<bool>) -> R<OpenClip> {
    let (p, info) = ensure_probe(&st, &clip_id)?;
    // WebView2（Chromium）原生可解 H.264/AAC；HEVC 依系统扩展，可能需要代理
    let direct = p.video.codec == "h264" || p.video.codec == "vp9" || p.video.codec == "av1";
    let proxy = {
        let c = st.db.lock().unwrap();
        clips::cache_hit(&c, &proxy_key(&clip_id, info.media_version)).map_err(db_err)?
    };
    let (play_path, note) = match &proxy {
        Some(px) if !direct || use_proxy.unwrap_or(false) => {
            (PathBuf::from(px), Some("正在用预览代理播放；精确选帧和导出仍以原片为准".to_string()))
        }
        _ if direct => (PathBuf::from(&info.path), None),
        _ => (
            PathBuf::from(&info.path),
            Some(format!("{} 编码在部分系统上无法直放，若黑屏请点「生成预览代理」", p.video.codec.to_uppercase())),
        ),
    };
    let size = std::fs::metadata(&play_path).map(|m| m.len()).unwrap_or(0);
    st.media.write().unwrap().insert(clip_id.clone(), MediaEntry { path: play_path, version: info.media_version, size });
    let dar = vm_core::SourceGeometry { width: p.video.width, height: p.video.height, sar: p.video.sar, rotation: p.video.rotation }.dar();
    Ok(OpenClip {
        url: format!("{}/{}?v={}&s={}", media_base("vmmedia"), clip_id, info.media_version, seq),
        clip_id,
        seq,
        media_version: info.media_version,
        probe: p,
        dar,
        direct_play: direct,
        has_proxy: proxy.is_some(),
        note,
    })
}

pub fn proxy_key(clip_id: &str, ver: i64) -> String {
    format!("proxy:{clip_id}:{ver}:v1")
}

/// 生成预览代理（H.264 720p，保持时间轴从原片首帧起算）。只用于浏览；逐帧确认与导出查原片。
#[tauri::command]
pub fn make_proxy(st: St, clip_id: String) -> R<String> {
    st.queue.enqueue("proxy", json!({"clip_id": clip_id}), Some(format!("proxy:{clip_id}")))
}

pub fn media_base(scheme: &str) -> String {
    if cfg!(windows) {
        format!("http://{scheme}.localhost")
    } else {
        format!("{scheme}://localhost")
    }
}

#[tauri::command]
pub fn set_playing(st: St, playing: bool) {
    st.playing.store(playing, std::sync::atomic::Ordering::SeqCst);
    st.queue.set_background_paused(playing);
}

#[tauri::command]
pub fn media_stats(st: St) -> crate::state::MediaStats {
    st.media_stats.lock().unwrap().clone()
}

#[derive(Serialize)]
pub struct FrameAt {
    pub index_in_window: usize,
    pub start_pts: String,
    pub end_pts: String,
    pub start_sec: f64,
    pub end_sec: f64,
}

/// 源帧定位：取目标附近窗口的真实帧 PTS 表（VFR 也准），返回覆盖/相邻帧的 [start, end)。
#[tauri::command]
pub fn resolve_frame(st: St, clip_id: String, pts: String, step: Step) -> R<FrameAt> {
    let (p, info) = ensure_probe(&st, &clip_id)?;
    let tools = st.tools()?;
    let t: i64 = pts.parse().map_err(|_| invalid("时间戳格式错误"))?;
    let tb = p.video.time_base;
    let sec = tb.mul_int(t).map_err(|_| invalid("时间戳溢出"))?.to_f64();
    let idx = vm_media::probe::frame_index(tools, Path::new(&info.path), p.video.index, Some(((sec - 2.0).max(0.0), sec + 2.0)))
        .map_err(|e| AppError::new(e.code(), e.to_string()))?;
    let fr = idx.resolve(t, step);
    let end_stream = p.video.start_pts + p.video.duration_pts;
    let end = if fr.index + 1 == idx.len() && sec + 2.0 >= tb.mul_int(end_stream).map(|r| r.to_f64()).unwrap_or(0.0) {
        end_stream.max(fr.end_pts)
    } else {
        fr.end_pts
    };
    Ok(FrameAt {
        index_in_window: fr.index,
        start_pts: fr.start_pts.to_string(),
        end_pts: end.to_string(),
        start_sec: tb.mul_int(fr.start_pts - p.video.start_pts).map(|r| r.to_f64()).unwrap_or(0.0),
        end_sec: tb.mul_int(end - p.video.start_pts).map(|r| r.to_f64()).unwrap_or(0.0),
    })
}

/// 截图：真实源帧（可选拉伸到 16:9），同一秒多次截图不覆盖。
#[tauri::command]
pub fn capture_frame(st: St, clip_id: String, sec: f64, stretch_w: Option<u32>, stretch_h: Option<u32>) -> R<String> {
    let (_p, info) = ensure_probe(&st, &clip_id)?;
    let tools = st.tools()?;
    std::fs::create_dir_all(&st.paths.shots).map_err(|e| AppError::new(codes::IO, e.to_string()))?;
    let stem = format!("{}_{:.3}s", Path::new(&info.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), sec);
    let out = fileops::unique_target(&st.paths.shots, &format!("{stem}.jpg"));
    let mut c = tools.ffmpeg_cmd();
    c.args(["-hide_banner", "-loglevel", "error", "-n", "-ss", &format!("{sec:.3}"), "-i"]).arg(&info.path).args([
        "-frames:v",
        "1",
        "-q:v",
        "2",
    ]);
    if let (Some(w), Some(h)) = (stretch_w, stretch_h) {
        c.args(["-vf", &format!("scale={w}:{h},setsar=1")]);
    }
    c.arg(&out);
    tools.run(c, "ffmpeg").map_err(|e| AppError::new(codes::IO, e.to_string()))?;
    Ok(out.to_string_lossy().to_string())
}

#[tauri::command]
pub fn reveal_path(path: String) -> R<()> {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path))
            .spawn()
            .map_err(|e| AppError::new(codes::IO, e.to_string()))?;
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
    Ok(())
}

#[tauri::command]
pub fn reveal_clip(st: St, clip_id: String) -> R<()> {
    let info = {
        let c = st.db.lock().unwrap();
        clips::get(&c, &clip_id).map_err(db_err)?
    }
    .ok_or_else(|| AppError::new(codes::NOT_FOUND, "素材不存在"))?;
    reveal_path(info.path)
}

// ------------------------------------------------------------------ 标记与文件操作

#[tauri::command]
pub fn set_annotation(st: St, app: tauri::AppHandle, clip_id: String, change: annotate::AnnotationChange) -> R<annotate::Annotation> {
    let a = {
        let c = st.db.lock().unwrap();
        annotate::set(&c, &clip_id, &change).map_err(db_err)?
    };
    st.reload_index()?;
    crate::background::emit_library(&app, &st);
    Ok(a)
}

#[tauri::command]
pub fn set_tags(st: St, app: tauri::AppHandle, clip_ids: Vec<String>, add: Vec<String>, remove: Vec<String>) -> R<()> {
    {
        let c = st.db.lock().unwrap();
        for id in &clip_ids {
            for t in &add {
                annotate::add_tag(&c, id, t).map_err(db_err)?;
            }
            for t in &remove {
                annotate::remove_tag(&c, id, t).map_err(db_err)?;
            }
        }
    }
    st.reload_index()?;
    crate::background::emit_library(&app, &st);
    Ok(())
}

fn project_refs(st: &AppState) -> Vec<String> {
    st.projects
        .lock()
        .unwrap()
        .values()
        .flat_map(|p| p.session.project().media.iter().filter_map(|m| m.clip_id.clone()).collect::<Vec<_>>())
        .collect()
}

#[tauri::command]
pub fn plan_files(st: St, clip_ids: Vec<String>, action: fileops::Action, dest: Option<String>) -> R<fileops::FilePlan> {
    let protected = project_refs(&st);
    let c = st.db.lock().unwrap();
    let p = fileops::plan(&c, &clip_ids, action, dest.as_deref().map(Path::new), &protected).map_err(db_err)?;
    Ok(p)
}

#[tauri::command]
pub fn apply_files(st: St, app: tauri::AppHandle, plan: fileops::FilePlan) -> R<Vec<fileops::ItemResult>> {
    let res = {
        let c = st.db.lock().unwrap();
        fileops::apply(&c, &plan, &fileops::recycle)
    };
    st.reload_index()?;
    crate::background::emit_library(&app, &st);
    Ok(res)
}

#[tauri::command]
pub fn find_duplicates(st: St) -> R<Vec<fileops::DuplicateGroup>> {
    let protected = project_refs(&st);
    let c = st.db.lock().unwrap();
    fileops::duplicates(&c, &protected).map_err(db_err)
}

#[tauri::command]
pub fn storage_stats(st: St) -> R<Value> {
    let c = st.db.lock().unwrap();
    let q = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    Ok(json!({
        "clips": q("SELECT count(*) FROM clips"),
        "clip_bytes": q("SELECT COALESCE(sum(size),0) FROM clips WHERE status != 'offline'"),
        "offline": q("SELECT count(*) FROM clips WHERE status='offline'"),
        "thumb_cache_bytes": q("SELECT COALESCE(sum(bytes),0) FROM cache_entries WHERE kind='thumb'"),
        "proxy_cache_bytes": q("SELECT COALESCE(sum(bytes),0) FROM cache_entries WHERE kind='proxy'"),
    }))
}

#[tauri::command]
pub fn clear_cache(st: St) -> R<Value> {
    let c = st.db.lock().unwrap();
    let (n1, _) = clips::evict(&c, "thumb", 0, &[]).map_err(db_err)?;
    let (n2, _) = clips::evict(&c, "proxy", 0, &[]).map_err(db_err)?;
    Ok(json!({"removed": n1 + n2}))
}

// ------------------------------------------------------------------ 旧版迁移

#[derive(Deserialize)]
pub struct ImportReq {
    pub kind: String, // config / manifest
    pub path: Option<String>,
}

#[tauri::command]
pub fn preview_import(st: St, req: ImportReq) -> R<legacy::ImportPreview> {
    let c = st.db.lock().unwrap();
    match req.kind.as_str() {
        "config" => {
            let p = req.path.map(PathBuf::from).or_else(legacy::legacy_config_path).ok_or_else(|| invalid("找不到旧版配置"))?;
            let cfg = legacy::read_config(&p).ok_or_else(|| AppError::new(codes::NOT_FOUND, "旧版配置文件不存在"))?;
            legacy::preview_config(&c, &cfg).map_err(db_err)
        }
        "manifest" => {
            let p = req.path.ok_or_else(|| invalid("请选择清单文件"))?;
            legacy::preview_manifest(&c, Path::new(&p)).map(|x| x.1).map_err(|e| invalid(e))
        }
        _ => Err(invalid("未知导入类型")),
    }
}

#[tauri::command]
pub fn commit_import(st: St, app: tauri::AppHandle, req: ImportReq, preview: legacy::ImportPreview) -> R<legacy::ImportPreview> {
    let r = {
        let c = st.db.lock().unwrap();
        match req.kind.as_str() {
            "config" => {
                let p = req.path.map(PathBuf::from).or_else(legacy::legacy_config_path).ok_or_else(|| invalid("找不到旧版配置"))?;
                let cfg = legacy::read_config(&p).ok_or_else(|| AppError::new(codes::NOT_FOUND, "旧版配置文件不存在"))?;
                legacy::commit_config(&c, &cfg, &preview)
            }
            "manifest" => legacy::commit_manifest(&c, Path::new(req.path.as_deref().unwrap_or("")), &preview),
            _ => Err("未知导入类型".into()),
        }
    }
    .map_err(|e| if e.starts_with("STALE") { AppError::new(codes::STALE_REVISION, e) } else { invalid(e) })?;
    st.reload_index()?;
    crate::background::emit_library(&app, &st);
    crate::background::watch_sources(&app);
    let _ = st.queue.enqueue("scan", json!({"source_id": null}), Some(format!("scan:all:{}", now_ms() / 2000)));
    Ok(r)
}

// ------------------------------------------------------------------ 工程

#[derive(Deserialize)]
pub struct NewItem {
    pub clip_id: String,
    pub in_pts: Option<String>,
    pub out_pts: Option<String>,
    pub fit: Option<Fit>,
}

#[derive(Deserialize)]
pub struct NewProjectReq {
    pub items: Vec<NewItem>,
    pub aspect: Option<AspectPreset>,
    pub fps: Option<i64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub name: Option<String>,
}

#[derive(Serialize)]
pub struct ProjectView {
    pub id: String,
    pub revision: u64,
    pub project: ProjectV1,
    pub path: Option<String>,
    pub dirty: bool,
    pub read_only: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub total_sec: f64,
    pub plan: Option<Value>,
    pub plan_error: Option<String>,
    pub upscaled: bool,
    pub offline: Vec<String>,
}

fn media_ref_for(st: &AppState, clip_id: &str, mid: &str) -> R<vm_core::MediaRef> {
    let (p, info) = ensure_probe(st, clip_id)?;
    let mut m = p.to_media_ref(mid, &info.path);
    m.clip_id = Some(clip_id.into());
    m.media_version = Some(info.media_version as u32);
    Ok(m)
}

fn view(st: &AppState, id: &str, slot: &ProjectSlot) -> ProjectView {
    let p = slot.session.project();
    let (plan, plan_error) = match RenderPlan::compile(p) {
        Ok(pl) => (Some(serde_json::to_value(&pl).unwrap()), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let offline: Vec<String> = p.media.iter().filter(|m| !Path::new(&m.path).is_file()).map(|m| m.id.clone()).collect();
    let _ = st;
    ProjectView {
        id: id.into(),
        revision: slot.session.revision(),
        total_sec: p.total_duration().map(|r| r.to_f64()).unwrap_or(0.0),
        upscaled: plan
            .as_ref()
            .map_or(false, |v| v["warnings"].as_array().map_or(false, |w| w.iter().any(|x| x.as_str().unwrap_or("").contains("放大")))),
        project: p.clone(),
        path: slot.path.as_ref().map(|x| x.to_string_lossy().to_string()),
        dirty: slot.dirty,
        read_only: slot.read_only,
        can_undo: slot.session.can_undo(),
        can_redo: slot.session.can_redo(),
        plan,
        plan_error,
        offline,
    }
}

#[tauri::command]
pub fn new_project(st: St, req: NewProjectReq) -> R<ProjectView> {
    if req.items.is_empty() {
        return Err(invalid("至少选择一段素材"));
    }
    let mut media = Vec::new();
    let mut segs = Vec::new();
    for (i, it) in req.items.iter().enumerate() {
        let mid = format!("m{}", i + 1);
        let m = media_ref_for(&st, &it.clip_id, &mid)?;
        let inp = it.in_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.start_pts);
        let outp = it.out_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.end_pts());
        segs.push(Segment {
            id: format!("seg-{}", i + 1),
            media_id: mid.clone(),
            in_pts: inp,
            out_pts: outp,
            fit: it.fit.unwrap_or(Fit::Stretch),
            speed: Rational::ONE,
            locked: false,
            transition: Transition::Cut,
            effects: vec![],
            extra: Default::default(),
        });
        media.push(m);
    }
    let canvas = match (req.width, req.height) {
        (Some(w), Some(h)) => Canvas::new(w, h).map_err(|e| invalid(e.to_string()))?,
        _ => default_canvas(&media[0].geometry(), req.aspect.unwrap_or(AspectPreset::Wide16x9)).0,
    };
    let mut output = OutputSpec::default_for(canvas);
    output.fps = Rational::int(req.fps.unwrap_or(60));
    let id = format!("p{:x}", now_ms());
    let project = ProjectV1 {
        version: 1,
        id: id.clone(),
        name: req.name.clone().or(Some("新集锦".into())),
        media,
        timeline: segs,
        output,
        provenance: Provenance { source: "manual".into(), synthetic: false, template: None, extra: Default::default() },
        extra: Default::default(),
    };
    project.validate().map_err(|e| invalid(e.to_string()))?;
    let slot = ProjectSlot { session: EditSession::new(project), path: None, dirty: true, read_only: false };
    let v = view(&st, &id, &slot);
    st.projects.lock().unwrap().insert(id, slot);
    Ok(v)
}

#[tauri::command]
pub fn get_project(st: St, id: String) -> R<ProjectView> {
    let g = st.projects.lock().unwrap();
    let slot = g.get(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    Ok(view(&st, &id, slot))
}

#[tauri::command]
pub fn apply_edit(st: St, id: String, expected_revision: u64, edit: Edit) -> R<ProjectView> {
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    if slot.read_only {
        return Err(invalid("高版本工程只读，请另存为副本后编辑"));
    }
    let r: EditResult =
        slot.session.apply(expected_revision, &edit).map_err(|e| AppError::new(e.code(), e.to_string()).entity(id.clone()))?;
    let _ = r;
    slot.dirty = true;
    autosave(&st, slot);
    Ok(view(&st, &id, slot))
}

#[tauri::command]
pub fn add_to_project(st: St, id: String, expected_revision: u64, items: Vec<NewItem>, index: Option<usize>) -> R<ProjectView> {
    let mut edits = Vec::new();
    let (existing_media, n_segs) = {
        let g = st.projects.lock().unwrap();
        let slot = g.get(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        let p = slot.session.project();
        (p.media.clone(), p.timeline.len())
    };
    let mut at = index.unwrap_or(n_segs);
    for it in items {
        let m = match existing_media.iter().find(|m| m.clip_id.as_deref() == Some(&it.clip_id)) {
            Some(m) => m.clone(),
            None => {
                let mid = format!("m{:x}", now_ms() + at as i64);
                let m = media_ref_for(&st, &it.clip_id, &mid)?;
                edits.push(Edit::AddMedia { media: m.clone() });
                m
            }
        };
        let seg = Segment {
            id: format!("seg-{:x}-{}", now_ms(), at),
            media_id: m.id.clone(),
            in_pts: it.in_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.start_pts),
            out_pts: it.out_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.end_pts()),
            fit: it.fit.unwrap_or(Fit::Stretch),
            speed: Rational::ONE,
            locked: false,
            transition: Transition::Cut,
            effects: vec![],
            extra: Default::default(),
        };
        edits.push(Edit::Insert { index: at, segment: seg });
        at += 1;
    }
    apply_edit(st, id, expected_revision, Edit::Batch { edits })
}

#[tauri::command]
pub fn undo_project(st: St, id: String, expected_revision: u64) -> R<ProjectView> {
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    slot.session.undo(expected_revision).map_err(|e| AppError::new(e.code(), e.to_string()))?;
    slot.dirty = true;
    Ok(view(&st, &id, slot))
}

#[tauri::command]
pub fn redo_project(st: St, id: String, expected_revision: u64) -> R<ProjectView> {
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    slot.session.redo(expected_revision).map_err(|e| AppError::new(e.code(), e.to_string()))?;
    slot.dirty = true;
    Ok(view(&st, &id, slot))
}

fn autosave(st: &AppState, slot: &ProjectSlot) {
    let p = slot.session.project();
    let path = st.paths.projects.join(".autosave").join(format!("{}.vmproj", p.id));
    let _ = write_atomic(&path, p.to_json_pretty().as_bytes());
}

/// 同目录临时文件 + 原子替换。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[tauri::command]
pub fn save_project(st: St, id: String, path: Option<String>) -> R<ProjectView> {
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    let target = match path.map(PathBuf::from).or_else(|| slot.path.clone()) {
        Some(p) => p,
        None => {
            let name = slot.session.project().name.clone().unwrap_or_else(|| "集锦".into());
            fileops::unique_target(&st.paths.projects, &format!("{name}.vmproj"))
        }
    };
    let json = slot.session.project().to_json_pretty();
    write_atomic(&target, json.as_bytes()).map_err(|e| AppError::new(codes::IO, format!("保存失败（草稿仍保留）：{e}")).retryable())?;
    slot.path = Some(target.clone());
    slot.dirty = false;
    slot.read_only = false;
    let p = slot.session.project().clone();
    let v = view(&st, &id, slot);
    drop(g);
    let c = st.db.lock().unwrap();
    c.execute(
        "INSERT INTO projects(id, path, name, updated_ms) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET path=excluded.path, name=excluded.name, updated_ms=excluded.updated_ms",
        params![p.id, target.to_string_lossy(), p.name, now_ms()],
    )
    .map_err(db_err)?;
    let _ = std::fs::remove_file(st.paths.projects.join(".autosave").join(format!("{}.vmproj", p.id)));
    Ok(v)
}

/// 另存：生成新 ID 的副本，原工程不变。
#[tauri::command]
pub fn save_project_as(st: St, id: String, name: String) -> R<ProjectView> {
    let copy = {
        let g = st.projects.lock().unwrap();
        let slot = g.get(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        let mut p = slot.session.project().clone();
        p.id = format!("p{:x}", now_ms());
        p.name = Some(name.clone());
        p
    };
    let nid = copy.id.clone();
    st.projects
        .lock()
        .unwrap()
        .insert(nid.clone(), ProjectSlot { session: EditSession::new(copy), path: None, dirty: true, read_only: false });
    let target = fileops::unique_target(&st.paths.projects, &format!("{name}.vmproj"));
    save_project(st, nid, Some(target.to_string_lossy().to_string()))
}

#[tauri::command]
pub fn open_project(st: St, path: String) -> R<ProjectView> {
    let text = std::fs::read_to_string(&path).map_err(|e| AppError::new(codes::IO, format!("无法读取工程：{e}")))?;
    let (project, read_only) = match ProjectV1::from_json(&text) {
        Ok(p) => (p, false),
        Err(vm_core::project::ProjectError::NewerVersion(v)) => {
            return Err(AppError::new(codes::INVALID, format!("工程版本 {v} 由更新的程序创建，本版本无法编辑")));
        }
        Err(e) => return Err(invalid(format!("工程文件无效：{e}"))),
    };
    let id = project.id.clone();
    // 自动保存比工程新 → 提示恢复
    let auto = st.paths.projects.join(".autosave").join(format!("{id}.vmproj"));
    let has_newer_autosave = auto.is_file()
        && std::fs::metadata(&auto).ok().and_then(|m| m.modified().ok()) > std::fs::metadata(&path).ok().and_then(|m| m.modified().ok());
    let slot = ProjectSlot { session: EditSession::new(project), path: Some(PathBuf::from(&path)), dirty: false, read_only };
    let mut v = view(&st, &id, &slot);
    if has_newer_autosave {
        v.plan_error = Some(v.plan_error.unwrap_or_default());
    }
    st.projects.lock().unwrap().insert(id, slot);
    Ok(v)
}

#[tauri::command]
pub fn list_projects(st: St) -> R<Vec<Value>> {
    let c = st.db.lock().unwrap();
    let mut s = c.prepare("SELECT id, path, name, updated_ms FROM projects ORDER BY updated_ms DESC LIMIT 50").map_err(db_err)?;
    let v = s
        .query_map([], |r| Ok(json!({"id": r.get::<_, String>(0)?, "path": r.get::<_, String>(1)?, "name": r.get::<_, Option<String>>(2)?, "updated_ms": r.get::<_, i64>(3)?})))
        .map_err(db_err)?
        .flatten()
        .filter(|v| Path::new(v["path"].as_str().unwrap_or("")).is_file())
        .collect();
    Ok(v)
}

#[tauri::command]
pub fn close_project(st: St, id: String, discard: bool) -> R<()> {
    let mut g = st.projects.lock().unwrap();
    if let Some(slot) = g.get(&id) {
        if slot.dirty && !discard {
            return Err(AppError::new("UNSAVED", "工程有未保存的修改"));
        }
    }
    g.remove(&id);
    Ok(())
}

/// 重连离线素材：核对流、时长和时间基，冲突交用户确认（返回差异，不自动替换）。
#[tauri::command]
pub fn reconnect_media(st: St, id: String, expected_revision: u64, media_id: String, new_path: String, force: bool) -> R<ProjectView> {
    let tools = st.tools()?;
    let pr = vm_media::probe(tools, Path::new(&new_path)).map_err(|e| AppError::new(e.code(), e.to_string()))?;
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    let old = slot.session.project().media(&media_id).cloned().ok_or_else(|| invalid("素材不在工程里"))?;
    let mut diffs = Vec::new();
    if pr.video.time_base != old.time_base {
        diffs.push("时间基不同");
    }
    if pr.video.duration_pts != old.duration_pts {
        diffs.push("时长不同");
    }
    if (pr.video.width, pr.video.height) != (old.width, old.height) {
        diffs.push("分辨率不同");
    }
    if !diffs.is_empty() && !force {
        return Err(AppError {
            code: "RECONNECT_MISMATCH".into(),
            message: format!("新文件与原素材不一致：{}", diffs.join("、")),
            entity_id: Some(media_id),
            retryable: true,
            details: json!(diffs),
        });
    }
    let mut m = pr.to_media_ref(&media_id, &new_path);
    m.clip_id = old.clip_id.clone();
    let segs_ok = slot
        .session
        .project()
        .timeline
        .iter()
        .filter(|s| s.media_id == media_id)
        .all(|s| s.in_pts >= m.start_pts && s.out_pts <= m.end_pts());
    if !segs_ok {
        return Err(invalid("新文件长度不足以覆盖工程里的区间"));
    }
    slot.session.apply(expected_revision, &Edit::ReplaceMedia { media: m }).map_err(|e| AppError::new(e.code(), e.to_string()))?;
    slot.dirty = true;
    Ok(view(&st, &id, slot))
}

// ------------------------------------------------------------------ 模板

#[derive(Deserialize)]
pub struct DraftReq {
    pub template_id: String,
    pub clip_ids: Vec<String>,
    pub base_project: Option<String>,
    pub aspect: Option<AspectPreset>,
}

#[derive(Serialize)]
pub struct DraftView {
    pub project: ProjectView,
    pub slots: Vec<vm_core::template::SlotResult>,
    pub complete: bool,
}

#[tauri::command]
pub fn draft_template(st: St, req: DraftReq) -> R<DraftView> {
    let t = vm_core::template::builtin_templates().into_iter().find(|t| t.id == req.template_id).ok_or_else(|| invalid("模板不存在"))?;
    let (_, idx) = st.index();
    let mut cands = Vec::new();
    for (i, cid) in req.clip_ids.iter().enumerate() {
        let Some(sum) = idx.iter().find(|c| &c.id == cid) else { continue };
        let m = match media_ref_for(&st, cid, &format!("m{}", i + 1)) {
            Ok(m) => m,
            Err(_) => continue, // 离线素材不参与
        };
        cands.push(vm_core::template::Candidate {
            media: m,
            kills: sum.kills.clamp(0, 255) as u8,
            match_key: sum.match_key.clone(),
            anchor_sec: sum.anchor_ms.map(|ms| Rational::new(ms, 1000).unwrap_or(Rational::ZERO)),
            anchor_confirmed: sum.anchor_ms.is_some(),
            favorite: sum.favorite,
            time_ms: sum.time_ms,
        });
    }
    let base = req.base_project.as_ref().and_then(|b| st.projects.lock().unwrap().get(b).map(|s| s.session.project().clone()));
    let canvas = match (&base, cands.first()) {
        (Some(b), _) => b.output.canvas().map_err(|e| invalid(e.to_string()))?,
        (None, Some(c)) => default_canvas(&c.media.geometry(), req.aspect.unwrap_or(AspectPreset::Wide16x9)).0,
        _ => Canvas::new(1280, 720).unwrap(),
    };
    let mut out = OutputSpec::default_for(canvas);
    out.fps = t.output_fps;
    let id = format!("p{:x}", now_ms());
    let d = vm_core::template::draft(&t, &cands, base.as_ref(), &id, out);
    let slot = ProjectSlot { session: EditSession::new(d.project.clone()), path: None, dirty: true, read_only: false };
    let pv = view(&st, &id, &slot);
    if !d.project.timeline.is_empty() {
        st.projects.lock().unwrap().insert(id, slot);
    }
    Ok(DraftView { project: pv, slots: d.slots, complete: d.complete })
}

// ------------------------------------------------------------------ 导出

#[derive(Deserialize)]
pub struct PlanReq {
    pub project_id: Option<String>,
    /// 单片快剪：直接给素材与区间
    pub clip_id: Option<String>,
    pub in_pts: Option<String>,
    pub out_pts: Option<String>,
    pub fit: Option<Fit>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<i64>,
}

#[derive(Serialize)]
pub struct PlanView {
    pub plan_id: String,
    pub plan: RenderPlan,
    pub estimate_bytes: u64,
    pub free_bytes: Option<u64>,
    pub encoder: Option<String>,
    pub encoder_label: Option<String>,
    pub out_dir: String,
    pub default_name: String,
}

#[tauri::command]
pub fn plan_export(st: St, req: PlanReq) -> R<PlanView> {
    let (project, name) = if let Some(pid) = &req.project_id {
        let g = st.projects.lock().unwrap();
        let slot = g.get(pid).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        let p = slot.session.project().clone();
        let n = p.name.clone().unwrap_or_else(|| "集锦".into());
        (p, n)
    } else {
        let cid = req.clip_id.clone().ok_or_else(|| invalid("缺少素材"))?;
        let m = media_ref_for(&st, &cid, "m1")?;
        let inp = req.in_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.start_pts);
        let outp = req.out_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.end_pts());
        let canvas = match (req.width, req.height) {
            (Some(w), Some(h)) => Canvas::new(w, h).map_err(|e| invalid(e.to_string()))?,
            _ => default_canvas(&m.geometry(), AspectPreset::Wide16x9).0,
        };
        let mut out = OutputSpec::default_for(canvas);
        out.fps = Rational::int(req.fps.unwrap_or(60));
        let stem = Path::new(&m.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "片段".into());
        let p = ProjectV1 {
            version: 1,
            id: format!("single-{cid}"),
            name: Some(stem.clone()),
            media: vec![m],
            timeline: vec![Segment {
                id: "seg-1".into(),
                media_id: "m1".into(),
                in_pts: inp,
                out_pts: outp,
                fit: req.fit.unwrap_or(Fit::Stretch),
                speed: Rational::ONE,
                locked: false,
                transition: Transition::Cut,
                effects: vec![],
                extra: Default::default(),
            }],
            output: out,
            provenance: Provenance { source: "quick".into(), synthetic: false, template: None, extra: Default::default() },
            extra: Default::default(),
        };
        (p, format!("{stem}_{}x{}", canvas.width, canvas.height))
    };
    // 源文件版本核对
    for m in &project.media {
        if !Path::new(&m.path).is_file() {
            return Err(
                AppError::new(codes::SOURCE_OFFLINE, format!("素材离线：{}", vm_library::paths::file_name(&m.path))).entity(m.id.clone())
            );
        }
    }
    let plan = RenderPlan::compile(&project).map_err(|e| invalid(e.to_string()))?;
    let enc = encoder_choice(&st);
    let out_dir = {
        let c = st.db.lock().unwrap();
        db::get_pref(&c, "export_dir")
    }
    .unwrap_or_else(|| st.paths.exports.to_string_lossy().to_string());
    let free = vm_media::export::free_space(Path::new(&out_dir))
        .or_else(|| vm_media::export::free_space(Path::new(&out_dir).parent().unwrap_or(Path::new("."))));
    let plan_id = format!("plan-{}", plan.fingerprint());
    let v = PlanView {
        estimate_bytes: vm_media::export::estimate_bytes(&plan),
        free_bytes: free,
        encoder: enc.map(|e| e.ffmpeg_name().into()),
        encoder_label: enc.map(|e| e.label().into()),
        plan_id: plan_id.clone(),
        plan: plan.clone(),
        out_dir,
        default_name: name,
    };
    st.plans.lock().unwrap().insert(plan_id, plan);
    Ok(v)
}

fn encoder_choice(st: &AppState) -> Option<vm_media::Encoder> {
    let c = st.db.lock().unwrap();
    let pref = db::get_pref(&c, "encoder");
    drop(c);
    let rep = st.encoders.lock().unwrap();
    let rep = rep.as_ref()?;
    if let Some(p) = pref {
        if let Some(e) = rep.results.iter().find(|r| r.encoder.ffmpeg_name() == p && r.available && r.decoded_ok) {
            return Some(e.encoder);
        }
    }
    rep.best(true)
}

#[derive(Deserialize)]
pub struct QueueReq {
    pub plan_id: String,
    pub request_id: String,
    pub out_dir: String,
    pub name: String,
    pub encoder: Option<String>,
}

#[tauri::command]
pub fn queue_export(st: St, req: QueueReq) -> R<String> {
    let plan = st
        .plans
        .lock()
        .unwrap()
        .get(&req.plan_id)
        .cloned()
        .ok_or_else(|| AppError::new(codes::STALE_REVISION, "导出计划已过期，请重新核对"))?;
    let enc = match &req.encoder {
        Some(n) => vm_media::encoders::ALL.into_iter().find(|e| e.ffmpeg_name() == n),
        None => encoder_choice(&st),
    }
    .ok_or_else(|| AppError::new(codes::NO_ENCODER, "没有可用的编码器（显卡和系统编码器都不可用）"))?;
    {
        let c = st.db.lock().unwrap();
        let _ = db::set_pref(&c, "export_dir", &req.out_dir);
    }
    st.queue.enqueue(
        "export",
        json!({"plan": plan, "out_dir": req.out_dir, "name": req.name, "encoder": enc}),
        Some(format!("export:{}", req.request_id)),
    )
}

#[tauri::command]
pub fn list_jobs(st: St) -> Vec<vm_jobs::JobSnapshot> {
    st.queue.list().into_iter().filter(|j| j.kind == "export" || !j.state.is_terminal()).take(50).collect()
}

#[tauri::command]
pub fn cancel_job(st: St, id: String) -> R<vm_jobs::JobSnapshot> {
    st.queue.cancel(&id)
}

#[tauri::command]
pub fn retry_job(st: St, id: String) -> R<String> {
    st.queue.retry(&id)
}

#[tauri::command]
pub fn encoder_report(st: St, refresh: bool) -> R<Option<vm_media::EncoderReport>> {
    if refresh {
        let tools = st.tools()?.clone();
        let rep = vm_media::encoders::probe_encoders(&tools, &st.paths.cache);
        let _ = std::fs::write(st.paths.cache.join("encoders.json"), serde_json::to_string(&rep).unwrap());
        *st.encoders.lock().unwrap() = Some(rep);
    }
    Ok(st.encoders.lock().unwrap().clone())
}

#[tauri::command]
pub fn app_info(st: St) -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "data_dir": st.paths.data,
        "projects_dir": st.paths.projects,
        "exports_dir": st.paths.exports,
        "ffmpeg": st.tools.as_ref().map(|t| t.version()),
        "pid": std::process::id(),
    })
}

pub fn _unused(_: Arc<AppState>) {}

/// 原声波形峰值（单声道 4 kHz 解码，按桶取峰值 0..1）。无音轨返回 None。
#[tauri::command]
pub fn waveform(st: St, clip_id: String, in_pts: String, out_pts: String, buckets: usize) -> R<Option<Vec<f32>>> {
    let (p, info) = ensure_probe(&st, &clip_id)?;
    if p.audio.is_none() {
        return Ok(None);
    }
    let tools = st.tools()?;
    let tb = p.video.time_base;
    let a: i64 = in_pts.parse().map_err(|_| invalid("时间戳格式错误"))?;
    let b: i64 = out_pts.parse().map_err(|_| invalid("时间戳格式错误"))?;
    let (sa, sb) = (tb.mul_int(a).map_err(|_| invalid("溢出"))?, tb.mul_int(b).map_err(|_| invalid("溢出"))?);
    let dur = sb.sub(sa).map_err(|_| invalid("溢出"))?;
    let mut c = tools.ffmpeg_cmd();
    c.args(["-hide_banner", "-loglevel", "error", "-ss", &sa.to_seconds_floor_us(), "-t", &dur.to_seconds_floor_us(), "-i"])
        .arg(&info.path)
        .args(["-vn", "-ac", "1", "-ar", "4000", "-f", "s16le", "pipe:1"]);
    let out = tools.run(c, "ffmpeg").map_err(|e| AppError::new(codes::IO, e.to_string()))?;
    let s: Vec<i16> = out.stdout.chunks_exact(2).map(|x| i16::from_le_bytes([x[0], x[1]])).collect();
    let n = buckets.clamp(8, 2000);
    if s.is_empty() {
        return Ok(Some(vec![0.0; n]));
    }
    let per = (s.len() as f64 / n as f64).max(1.0);
    let v = (0..n)
        .map(|i| {
            let (lo, hi) = ((i as f64 * per) as usize, (((i + 1) as f64 * per) as usize).min(s.len()));
            s[lo.min(s.len())..hi.max(lo.min(s.len()))].iter().map(|x| x.unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0
        })
        .collect();
    Ok(Some(v))
}

// ------------------------------------------------------------------ 播放诊断基准（仅当设置 VM_BENCH_PLAY 时启用）

#[tauri::command]
pub fn bench_config() -> Option<Value> {
    let dir = std::env::var("VM_BENCH_PLAY").ok()?;
    let rounds: u32 = std::env::var("VM_BENCH_ROUNDS").ok().and_then(|x| x.parse().ok()).unwrap_or(5);
    let expect: u32 = std::env::var("VM_BENCH_CLIPS").ok().and_then(|x| x.parse().ok()).unwrap_or(10);
    let perf02 = std::env::var("VM_BENCH_PERF02").is_ok();
    Some(json!({"dir": dir, "rounds": rounds, "clips": expect, "perf02": perf02}))
}

#[tauri::command]
pub fn save_bench(st: St, report: Value) -> R<String> {
    let p = st.paths.data.join("bench-play.json");
    let mut report = report;
    report["media_stats"] = serde_json::to_value(st.media_stats.lock().unwrap().clone()).unwrap();
    write_atomic(&p, serde_json::to_string_pretty(&report).unwrap().as_bytes()).map_err(|e| AppError::new(codes::IO, e.to_string()))?;
    Ok(p.to_string_lossy().to_string())
}

#[tauri::command]
pub fn exit_app(app: tauri::AppHandle) {
    app.exit(0);
}
