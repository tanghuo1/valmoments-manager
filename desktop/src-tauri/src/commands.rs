//! IPC 命令（下划线命名）。组件只调这些命令；文件一律用 Rust 端登记的素材 ID 访问。

use crate::state::{db_err, invalid, AppState, MediaEntry, ProjectSlot, Recovery, St};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vm_core::canvas::{aspect_label, canvas_for, default_canvas, AspectPreset, Canvas, Fit};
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

/// 第七轮 A：结果 JSON 附三段耗时（接收、检索、序列化）与原样带回的 request_id，前端按 request_id 合并自己的 5 个时点。
#[tauri::command]
pub fn search_clips(st: St, query: search::Query, selected: Option<Vec<String>>) -> R<Box<serde_json::value::RawValue>> {
    search_clips_inner(&st, query, selected)
}

pub fn search_clips_inner(st: &AppState, query: search::Query, selected: Option<Vec<String>>) -> R<Box<serde_json::value::RawValue>> {
    let entered = std::time::Instant::now();
    let (ver, idx) = st.index();
    let ready = std::time::Instant::now();
    let (s, _) = search::search_json(&idx, ver, &query, &selected.unwrap_or_default(), entered, ready);
    serde_json::value::RawValue::from_string(s).map_err(|e| AppError::new(codes::IO, format!("检索结果编码失败：{e}")))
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
    /// 原始比例标签（按约分后的 DAR，计入 SAR 与旋转）
    pub aspect_label: String,
    /// 方向校正后的显示尺寸（宽按 SAR 换算）
    pub display_w: u32,
    pub display_h: u32,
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
    let geo = vm_core::SourceGeometry { width: p.video.width, height: p.video.height, sar: p.video.sar, rotation: p.video.rotation };
    let dar = geo.dar();
    let disp = vm_core::canvas::original_canvas(&geo, geo.oriented().1);
    Ok(OpenClip {
        aspect_label: aspect_label(dar),
        display_w: disp.width,
        display_h: disp.height,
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

/// 受保护素材：内存中打开的工程 + 已保存的工程文件 + 自动保存草稿里引用的全部素材。
/// 关闭工程后再删除也要受保护（R6）。
pub fn project_refs(st: &AppState) -> Vec<String> {
    let mut ids: std::collections::BTreeSet<String> = st
        .projects
        .lock()
        .unwrap()
        .values()
        .flat_map(|p| p.session.project().media.iter().filter_map(|m| m.clip_id.clone()).collect::<Vec<_>>())
        .collect();
    let mut files: Vec<PathBuf> = {
        let c = st.db.lock().unwrap();
        let mut v = Vec::new();
        if let Ok(mut s) = c.prepare("SELECT path FROM projects") {
            if let Ok(rows) = s.query_map([], |r| r.get::<_, String>(0)) {
                v.extend(rows.flatten().map(PathBuf::from));
            }
        }
        v
    };
    for dir in [st.paths.projects.clone(), st.paths.projects.join(".autosave"), st.paths.projects.join(".autosave").join("pending")] {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "vmproj")));
        }
    }
    files.sort();
    files.dedup();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        for m in v["media"].as_array().into_iter().flatten() {
            if let Some(id) = m["clip_id"].as_str() {
                ids.insert(id.to_string());
            }
        }
    }
    ids.into_iter().collect()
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
    // 执行时重新计算受保护集合：确认期间新建、保存的工程同样受保护
    let protected = project_refs(&st);
    let res = {
        let c = st.db.lock().unwrap();
        fileops::apply(&c, &plan, &protected, &fileops::recycle)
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
    let pv = {
        let c = st.db.lock().unwrap();
        match req.kind.as_str() {
            "config" => {
                let p = req.path.map(PathBuf::from).or_else(legacy::legacy_config_path).ok_or_else(|| invalid("找不到旧版配置"))?;
                let cfg = legacy::read_config(&p).ok_or_else(|| AppError::new(codes::NOT_FOUND, "旧版配置文件不存在"))?;
                legacy::preview_config(&c, &cfg).map_err(db_err)
            }
            "manifest" => {
                let p = req.path.ok_or_else(|| invalid("请选择清单文件"))?;
                legacy::preview_manifest(&c, Path::new(&p)).map(|x| x.1).map_err(invalid)
            }
            _ => Err(invalid("未知导入类型")),
        }
    }?;
    // 预检快照由后端保存（含每个文件的身份），提交只认这一份，不信任界面传回的内容
    st.imports.lock().unwrap().insert(pv.id.clone(), pv.clone());
    Ok(pv)
}

#[tauri::command]
pub fn commit_import(st: St, app: tauri::AppHandle, req: ImportReq, preview: legacy::ImportPreview) -> R<legacy::ImportPreview> {
    let stored = st.imports.lock().unwrap().remove(&preview.id);
    let preview = match stored {
        Some(p) if p.items == preview.items && p.manifest_hash == preview.manifest_hash => p,
        _ => return Err(AppError::new(codes::STALE_REVISION, "预检已过期或已提交过，请重新预检")),
    };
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

#[derive(Serialize, Debug)]
pub struct ProjectView {
    pub id: String,
    pub revision: u64,
    pub project: ProjectV1,
    pub path: Option<String>,
    pub dirty: bool,
    pub read_only: bool,
    /// 只读原因（后端统一判定，界面原样显示）
    pub read_only_reason: Option<String>,
    /// 恢复的草稿对不上原路径上的文件：不会保存回原位置，可另存为新工程（草稿保留）
    pub conflict: Option<String>,
    /// 时间线用到、却没有可信来源（引用身份或素材库记录）的素材：不能预览以外的导出，需先确认来源
    pub unverified: Vec<String>,
    /// 打开或恢复时额外保全的磁盘草稿（待恢复列表里的键）
    pub protected: Vec<String>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub total_sec: f64,
    pub plan: Option<Value>,
    pub plan_error: Option<String>,
    pub upscaled: bool,
    pub offline: Vec<String>,
    /// 素材库里已被替换或内容已更新的素材（媒体版本不符），重新连接核对后才能导出
    pub changed: Vec<String>,
    pub autosave_error: Option<String>,
    pub recovery: Option<Recovery>,
    /// 「恢复草稿」前当前编辑另存成的待处理副本键
    pub saved_current: Option<String>,
    /// 第七轮 W3：上次保存登记失败且文件没能还原（真实状态与备份位置）。为空表示没有未处理的保存故障
    pub save_issue: Option<String>,
}

fn media_ref_for(st: &AppState, clip_id: &str, mid: &str) -> R<vm_core::MediaRef> {
    let (p, info) = ensure_probe(st, clip_id)?;
    let mut m = p.to_media_ref(mid, &info.path);
    m.clip_id = Some(clip_id.into());
    m.media_version = Some(info.media_version as u32);
    // 身份取素材库扫描时记录的那份（不是此刻磁盘上的），这样扫描后才换的片也能在导出前被发现
    m.ident = vm_library::identity::from_db(&st.db.lock().unwrap(), clip_id);
    Ok(m)
}

/// 时间线实际用到的素材 ID（移出时间线的素材仍留在工程里供撤销，但不参与离线/变更判断和导出依赖）。
fn used_media(p: &ProjectV1) -> std::collections::BTreeSet<String> {
    p.used_media_ids()
}

/// 导出依赖的源文件身份：引用里记录的（便携工程）→ 素材库记录。都没有 → 待核对，拒绝规划与入队，
/// 不再拿此刻磁盘上的同名文件当原件（用户在工程里「确认来源」登记所选文件后才能导出）。
fn export_guards(st: &AppState, p: &ProjectV1) -> Result<Vec<vm_library::identity::Guard>, AppError> {
    let (g, unverified) = vm_library::identity::trusted_guards(p, &st.db.lock().unwrap());
    if !unverified.is_empty() {
        let names: Vec<String> = unverified.iter().filter_map(|id| p.media(id)).map(|m| vm_library::paths::file_name(&m.path)).collect();
        return Err(AppError {
            code: "SOURCE_UNVERIFIED".into(),
            message: format!("{} 份素材的来源还没核对：{}。请在工程里确认来源（登记所选文件）后再导出", unverified.len(), names.join("、")),
            entity_id: unverified.first().cloned(),
            retryable: false,
            details: json!(unverified),
        });
    }
    Ok(g)
}

fn guard_error(p: &ProjectV1, media_id: &str, e: &vm_library::identity::Mismatch) -> AppError {
    let name = p.media(media_id).map(|m| vm_library::paths::file_name(&m.path)).unwrap_or_default();
    let code = if matches!(e, vm_library::identity::Mismatch::Offline) { codes::SOURCE_OFFLINE } else { codes::OUTPUT_CHANGED };
    AppError::new(code, e.message(&name)).entity(media_id.to_string())
}

fn view(st: &AppState, id: &str, slot: &ProjectSlot) -> ProjectView {
    let p = slot.session.project();
    let (plan, plan_error) = match RenderPlan::compile(p) {
        Ok(pl) => (Some(serde_json::to_value(&pl).unwrap()), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let used = used_media(p);
    let offline: Vec<String> =
        p.media.iter().filter(|m| used.contains(&m.id) && !Path::new(&m.path).is_file()).map(|m| m.id.clone()).collect();
    let changed = changed_media(st, p);
    ProjectView {
        changed,
        autosave_error: slot.autosave_error.clone(),
        recovery: slot.recovery.clone(),
        saved_current: slot.saved_current.clone(),
        save_issue: slot.unrestored.as_ref().and_then(|j| j.error.clone()),
        id: id.into(),
        revision: slot.session.revision(),
        total_sec: p.total_duration().map(|r| r.to_f64()).unwrap_or(0.0),
        upscaled: plan
            .as_ref()
            .is_some_and(|v| v["warnings"].as_array().is_some_and(|w| w.iter().any(|x| x.as_str().unwrap_or("").contains("放大")))),
        project: p.clone(),
        path: slot.path.as_ref().map(|x| x.to_string_lossy().to_string()),
        dirty: slot.dirty,
        read_only: slot.read_only.is_some(),
        read_only_reason: slot.read_only.as_ref().map(|r| r.message()),
        conflict: slot.conflict.clone(),
        protected: slot.protected.clone(),
        can_undo: slot.session.can_undo(),
        can_redo: slot.session.can_redo(),
        plan,
        plan_error,
        offline,
        unverified: vm_library::identity::trusted_guards(p, &st.db.lock().unwrap()).1,
    }
}

/// 工程里的素材与素材库当前记录比对：库记录已被取代（同路径换了文件）、路径不同、或媒体版本变化 → 视为已变化。
/// 没有库 ID 的素材（外部工程）只看文件是否存在。
fn changed_media(st: &AppState, p: &ProjectV1) -> Vec<String> {
    let used = used_media(p);
    let c = st.db.lock().unwrap();
    p.media
        .iter()
        .filter(|m| used.contains(&m.id))
        .filter(|m| {
            let Some(cid) = &m.clip_id else { return false };
            let row: Option<(String, i64, Option<String>)> = c
                .query_row("SELECT path_key, media_version, superseded_by FROM clips WHERE id=?1", params![cid], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .ok();
            match row {
                None => false, // 库里没有（工程来自别处），按路径处理
                Some((k, v, sup)) => {
                    sup.is_some() || k != vm_library::paths::path_key(&m.path) || m.media_version.is_some_and(|mv| mv as i64 != v)
                }
            }
        })
        // 未重扫前就被换掉的文件：库记录还没变，但磁盘身份已与引用时不同
        .chain(p.media.iter().filter(|m| used.contains(&m.id)).filter(|m| {
            m.ident.as_ref().is_some_and(|id| {
                matches!(
                    vm_library::identity::check(id, Path::new(&m.path)),
                    Err(vm_library::identity::Mismatch::Replaced(_) | vm_library::identity::Mismatch::Changing(_))
                )
            })
        }))
        .map(|m| m.id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[tauri::command]
pub fn new_project(st: St, req: NewProjectReq) -> R<ProjectView> {
    new_project_inner(&st, req)
}

/// 选片 → 新工程（命令层可测入口）
pub fn new_project_inner(st: &AppState, req: NewProjectReq) -> R<ProjectView> {
    if req.items.is_empty() {
        return Err(invalid("至少选择一段素材"));
    }
    let mut media = Vec::new();
    let mut segs = Vec::new();
    for (i, it) in req.items.iter().enumerate() {
        let mid = format!("m{}", i + 1);
        let m = media_ref_for(st, &it.clip_id, &mid)?;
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
    let mut slot = ProjectSlot::new(EditSession::new(project), None, true);
    // 新建未保存的工程也立即写自动保存，崩溃后可在启动时找回
    slot.autosave_error = autosave(st, &mut slot).err();
    let v = view(st, &id, &slot);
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
    apply_edit_inner(&st, id, expected_revision, edit)
}

pub fn apply_edit_inner(st: &AppState, id: String, expected_revision: u64, edit: Edit) -> R<ProjectView> {
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    writable(slot, &id)?;
    let r: EditResult =
        slot.session.apply(expected_revision, &edit).map_err(|e| AppError::new(e.code(), e.to_string()).entity(id.clone()))?;
    let _ = r;
    slot.dirty = true;
    slot.autosave_error = autosave(st, slot).err();
    Ok(view(st, &id, slot))
}

#[tauri::command]
pub fn add_to_project(st: St, id: String, expected_revision: u64, items: Vec<NewItem>, index: Option<usize>) -> R<ProjectView> {
    add_to_project_inner(&st, id, expected_revision, items, index)
}

pub fn add_to_project_inner(
    st: &AppState,
    id: String,
    expected_revision: u64,
    items: Vec<NewItem>,
    index: Option<usize>,
) -> R<ProjectView> {
    let mut edits = Vec::new();
    let (existing_media, n_segs) = {
        let g = st.projects.lock().unwrap();
        let slot = g.get(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        writable(slot, &id)?;
        let p = slot.session.project();
        (p.media.clone(), p.timeline.len())
    };
    let mut at = index.unwrap_or(n_segs);
    for it in items {
        let m = match existing_media.iter().find(|m| m.clip_id.as_deref() == Some(&it.clip_id)) {
            Some(m) => m.clone(),
            None => {
                let mid = format!("m{:x}", now_ms() + at as i64);
                let m = media_ref_for(st, &it.clip_id, &mid)?;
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
    apply_edit_inner(st, id, expected_revision, Edit::Batch { edits })
}

/// 用素材库里的一段替换时间线上的一段：添加素材（如需要）与替换合成一次编辑，
/// 校验一次修订号、一条撤销记录；任何一步失败工程保持原样，不留中间片段。
#[tauri::command]
pub fn replace_segment(st: St, id: String, expected_revision: u64, segment_id: String, item: NewItem) -> R<ProjectView> {
    replace_segment_inner(&st, id, expected_revision, segment_id, item)
}

pub fn replace_segment_inner(st: &AppState, id: String, expected_revision: u64, segment_id: String, item: NewItem) -> R<ProjectView> {
    let existing = {
        let g = st.projects.lock().unwrap();
        let slot = g.get(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        writable(slot, &id)?;
        if slot.session.revision() != expected_revision {
            return Err(AppError::new(codes::STALE_REVISION, "工程已有新的修改，请重试").entity(id.clone()));
        }
        let p = slot.session.project();
        if !p.timeline.iter().any(|s| s.id == segment_id) {
            return Err(AppError::new(codes::NOT_FOUND, "片段已不在时间线上").entity(segment_id));
        }
        p.media.clone()
    };
    let mut edits = Vec::new();
    let cur_ver = {
        let c = st.db.lock().unwrap();
        c.query_row("SELECT media_version FROM clips WHERE id=?1", params![item.clip_id], |r| r.get::<_, i64>(0)).ok()
    };
    let m = match existing
        .iter()
        .find(|m| m.clip_id.as_deref() == Some(&item.clip_id) && cur_ver.is_none_or(|v| m.media_version.is_none_or(|mv| mv as i64 == v)))
    {
        Some(m) => m.clone(),
        None => {
            let mid = format!("m{:x}", now_ms());
            let m = media_ref_for(st, &item.clip_id, &mid)?;
            edits.push(Edit::AddMedia { media: m.clone() });
            m
        }
    };
    let inp = item.in_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.start_pts);
    let outp = item.out_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.end_pts());
    edits.push(Edit::Replace { segment_id, media_id: m.id.clone(), in_pts: inp, out_pts: outp });
    apply_edit_inner(st, id, expected_revision, Edit::Batch { edits })
}

#[tauri::command]
pub fn undo_project(st: St, id: String, expected_revision: u64) -> R<ProjectView> {
    undo_project_inner(&st, id, expected_revision)
}

pub fn undo_project_inner(st: &AppState, id: String, expected_revision: u64) -> R<ProjectView> {
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    writable(slot, &id)?;
    slot.session.undo(expected_revision).map_err(|e| AppError::new(e.code(), e.to_string()))?;
    slot.dirty = true;
    slot.autosave_error = autosave(st, slot).err();
    Ok(view(st, &id, slot))
}

#[tauri::command]
pub fn redo_project(st: St, id: String, expected_revision: u64) -> R<ProjectView> {
    redo_project_inner(&st, id, expected_revision)
}

pub fn redo_project_inner(st: &AppState, id: String, expected_revision: u64) -> R<ProjectView> {
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    writable(slot, &id)?;
    slot.session.redo(expected_revision).map_err(|e| AppError::new(e.code(), e.to_string()))?;
    slot.dirty = true;
    slot.autosave_error = autosave(st, slot).err();
    Ok(view(st, &id, slot))
}

/// 写入许可：只读工程（归档失败）拒绝一切原位写入；返回 READ_ONLY 与原因
fn writable(slot: &ProjectSlot, id: &str) -> Result<(), AppError> {
    slot.ensure_writable().map_err(|m| AppError::new("READ_ONLY", m).entity(id.to_string()))
}

fn drafts(st: &AppState) -> vm_library::drafts::DraftStore {
    vm_library::drafts::DraftStore::new(st.paths.projects.join(".autosave"))
}

/// 自动保存（会话草稿）：失败返回原因（界面显示，不吞掉）。测试可用 VM_FAIL_AUTOSAVE=1 注入失败。
/// 只写会话草稿；待处理的恢复副本在另一个目录，不会被覆盖。
fn autosave(st: &AppState, slot: &mut ProjectSlot) -> Result<(), String> {
    if slot.read_only.is_some() {
        return Ok(());
    }
    if std::env::var_os("VM_FAIL_AUTOSAVE").is_some() {
        return Err("自动保存失败（测试注入）".into());
    }
    vm_library::workspace::autosave(&drafts(st), slot)
}

fn mtime_ms(p: &Path) -> Option<i64> {
    std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as i64)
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
pub fn save_project(st: St, id: String, path: Option<String>, expected_revision: Option<u64>) -> R<ProjectView> {
    save_project_inner(&st, id, path, expected_revision)
}

fn save_project_inner(st: &AppState, id: String, path: Option<String>, expected_revision: Option<u64>) -> R<ProjectView> {
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    // 只读（归档失败）：不论保存到原路径还是别的路径都拒绝——同一工程 ID 写出去会解除保护；只能另存为新工程
    writable(slot, &id)?;
    // 保存的必须是用户确认时看到的版本；之后又有新编辑 → 拒绝，让界面重新确认
    if let Some(er) = expected_revision {
        if er != slot.session.revision() {
            return Err(AppError::new(codes::STALE_REVISION, "保存期间工程又有新的修改，请再确认一次").entity(id));
        }
    }
    if std::env::var_os("VM_FAIL_SAVE").is_some() {
        return Err(AppError::new(codes::DISK_FULL, "保存失败：磁盘空间不足（测试注入），草稿仍保留").retryable());
    }
    let target = match path.map(PathBuf::from).or_else(|| slot.path.clone()) {
        Some(p) => p,
        None => {
            let name = slot.session.project().name.clone().unwrap_or_else(|| "集锦".into());
            fileops::unique_target(&st.paths.projects, &format!("{name}.vmproj"))
        }
    };
    // 统一保存服务：只覆盖打开或上次保存时的那一份，新目标不覆盖已有文件，登记失败还原文件
    let c = st.db.lock().unwrap();
    vm_library::workspace::save_detailed(&drafts(st), &c, slot, &target, now_ms()).map_err(|e| {
        use vm_library::workspace::SaveError;
        match e {
            SaveError::ReadOnly(m) => AppError::new("READ_ONLY", m).entity(id.clone()),
            SaveError::Conflict(m) => AppError::new("SAVE_CONFLICT", m).entity(id.clone()),
            SaveError::Exists(m) => AppError::new("SAVE_EXISTS", m).entity(id.clone()),
            SaveError::Io(e) => {
                let code = if e.raw_os_error() == Some(112) || e.raw_os_error() == Some(28) { codes::DISK_FULL } else { codes::IO };
                AppError::new(code, format!("保存失败（草稿仍保留）：{e}")).retryable()
            }
            SaveError::Db(m) => AppError::new("DB", m).retryable(),
            // 登记失败且文件未还原：如实报告，不说「已恢复原状」；草稿与备份都保留
            SaveError::RollbackFailed(m) => AppError::new("SAVE_NOT_RESTORED", m).entity(id.clone()).retryable(),
        }
    })?;
    drop(c);
    Ok(view(st, &id, slot))
}

/// 另存：生成新 ID 的副本，原工程不变。
#[tauri::command]
pub fn save_project_as(st: St, id: String, name: String) -> R<ProjectView> {
    let copy = {
        let g = st.projects.lock().unwrap();
        let slot = g.get(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        // 另存为新工程：新 ID；原工程（含只读状态）不变
        vm_library::workspace::save_as_copy(slot, &format!("p{:x}", now_ms()), &name)
    };
    let nid = copy.session.project().id.clone();
    st.projects.lock().unwrap().insert(nid.clone(), copy);
    let target = fileops::unique_target(&st.paths.projects, &format!("{name}.vmproj"));
    save_project_inner(&st, nid, Some(target.to_string_lossy().to_string()), None)
}

#[tauri::command]
pub fn open_project(st: St, path: String) -> R<ProjectView> {
    open_project_inner(&st, path)
}

pub fn open_project_inner(st: &AppState, path: String) -> R<ProjectView> {
    // 先只读解析拿到工程 ID，确认没有同 ID 的未保存会话，再走统一的打开前检查
    let text = std::fs::read_to_string(&path).map_err(|e| AppError::new(codes::IO, format!("无法读取工程：{e}")))?;
    if let Ok(p) = ProjectV1::from_json(&text) {
        if st.projects.lock().unwrap().get(&p.id).is_some_and(|o| o.dirty) {
            return Err(AppError::new("UNSAVED", "同一个工程已经打开且有未保存的修改，请先保存或关闭"));
        }
    }
    let slot = vm_library::workspace::open_file(&drafts(st), Path::new(&path)).map_err(open_err)?;
    let id = slot.session.project().id.clone();
    let v = view(st, &id, &slot);
    st.projects.lock().unwrap().insert(id, slot);
    Ok(v)
}

fn open_err(e: vm_library::workspace::OpenError) -> AppError {
    use vm_library::workspace::OpenError;
    match e {
        OpenError::Io(m) => AppError::new(codes::IO, m),
        OpenError::Invalid(m) => invalid(m),
        OpenError::Newer(v) => AppError::new(codes::INVALID, format!("工程版本 {v} 由更新的程序创建，本版本无法编辑，原文件未改动")),
    }
}

/// 处理恢复：restore=载入待处理副本为未保存工程（会话草稿写好后才删副本）；
/// discard=保留原版并删除这份待处理副本；later=收起提示，副本保留在恢复列表里。
#[tauri::command]
pub fn resolve_recovery(st: St, id: String, action: String, expected_revision: Option<u64>) -> R<ProjectView> {
    resolve_recovery_inner(&st, id, action, expected_revision)
}

pub fn resolve_recovery_inner(st: &AppState, id: String, action: String, expected_revision: Option<u64>) -> R<ProjectView> {
    use vm_library::workspace::RecoveryError;
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    vm_library::workspace::resolve_recovery(&drafts(st), slot, &action, expected_revision).map_err(|e| match e {
        RecoveryError::Stale => AppError::new(codes::STALE_REVISION, "恢复前工程又有新的修改，请再确认一次").entity(id.clone()),
        RecoveryError::Io(m) => AppError::new(codes::IO, m).retryable(),
        RecoveryError::ReadOnly(m) => AppError::new("READ_ONLY", m).entity(id.clone()),
    })?;
    Ok(view(st, &id, slot))
}

/// 从恢复列表再次进入一份待处理副本：工程已打开 → 重新显示恢复选择；未打开 → 打开工程文件（若有）并显示选择。
#[tauri::command]
pub fn reopen_pending(st: St, key: String) -> R<ProjectView> {
    reopen_pending_inner(&st, key)
}

pub fn reopen_pending_inner(st: &AppState, key: String) -> R<ProjectView> {
    let store = drafts(st);
    let pd = store.find_pending(&key).ok_or_else(|| AppError::new(codes::NOT_FOUND, "这份草稿已不存在"))?;
    {
        let mut g = st.projects.lock().unwrap();
        if let Some(slot) = g.get_mut(&pd.project_id) {
            // 工程已在内存：换成这份草稿的提示，并用同一个来源核对函数标出能否写回原位置
            slot.recovery = Some(vm_library::workspace::pending_recovery(&pd, slot.path.as_deref().and_then(mtime_ms)));
            vm_library::workspace::annotate_recovery(&store, slot);
            return Ok(view(st, &pd.project_id, slot));
        }
    }
    // 未打开：统一的打开前检查——磁盘上较新的会话草稿先保全，之后恢复或自动保存都不会覆盖它
    let slot = {
        let c = st.db.lock().unwrap();
        vm_library::workspace::reopen_pending(&store, &c, &key).map_err(open_err)?
    };
    let v = view(st, &pd.project_id, &slot);
    st.projects.lock().unwrap().insert(pd.project_id.clone(), slot);
    Ok(v)
}

/// 启动时找回：自动保存草稿没有对应的已保存工程，或比工程文件新（崩溃前未保存的修改）。
#[tauri::command]
pub fn list_recoverable(st: St) -> R<Vec<Value>> {
    let saved: std::collections::HashMap<String, String> = {
        let c = st.db.lock().unwrap();
        let mut s = c.prepare("SELECT id, path FROM projects").map_err(db_err)?;
        let v = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db_err)?.flatten().collect();
        v
    };
    let open: Vec<String> = st.projects.lock().unwrap().keys().cloned().collect();
    let mut out = Vec::new();
    // 待处理副本（选择「稍后处理」或上次没处理完的）：一律列出，可再次进入
    for pd in drafts(&st).list_pending() {
        let ok = drafts(&st).load_pending(&pd.key).is_ok();
        out.push(json!({"id": pd.project_id, "key": pd.key, "name": pd.name, "autosave_path": pd.path, "autosave_ms": pd.draft_ms.unwrap_or(pd.archived_ms),
            "saved_path": saved.get(&pd.project_id), "segments": pd.segments, "pending": true, "readable": ok}));
    }
    let Ok(rd) = std::fs::read_dir(st.paths.projects.join(".autosave")) else { return Ok(out) };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "vmproj") {
            continue;
        }
        let pr = match std::fs::read_to_string(&p)
            .map_err(|e| e.to_string())
            .and_then(|t| ProjectV1::from_json(&t).map_err(|e| e.to_string()))
        {
            Ok(pr) => pr,
            Err(_) => {
                // 读不了或无法解析：照列（不可恢复，但也不会被清理），打开对应工程时原样归档
                out.push(
                    json!({"id": p.file_stem().map(|x| x.to_string_lossy().to_string()), "name": null, "autosave_path": p.to_string_lossy(),
                    "autosave_ms": mtime_ms(&p), "saved_path": null, "segments": 0, "readable": false}),
                );
                continue;
            }
        };
        if open.contains(&pr.id) {
            continue;
        }
        let am = mtime_ms(&p);
        let file = saved.get(&pr.id).filter(|f| Path::new(f).is_file());
        // 第七轮 W1：不按文件时间判断谁新——会话草稿内容与已保存工程不同就列出（外部程序改盘后时间可能更新）
        let newer = match file {
            None => true,
            Some(f) => match std::fs::read(f) {
                Ok(b) => ProjectV1::from_json(&String::from_utf8_lossy(&b)).ok().as_ref() != Some(&pr),
                Err(_) => true,
            },
        };
        if newer {
            out.push(json!({"id": pr.id, "name": pr.name, "autosave_path": p.to_string_lossy(), "autosave_ms": am,
                "saved_path": file, "segments": pr.timeline.len()}));
        }
    }
    Ok(out)
}

/// 打开一份自动保存草稿（崩溃找回）：作为未保存工程打开，保存时写回原工程路径（若有）。
#[tauri::command]
pub fn open_autosave(st: St, id: String) -> R<ProjectView> {
    open_autosave_inner(&st, id)
}

pub fn open_autosave_inner(st: &AppState, id: String) -> R<ProjectView> {
    if st.projects.lock().unwrap().get(&id).is_some_and(|o| o.dirty) {
        return Err(AppError::new("UNSAVED", "同一个工程已经打开且有未保存的修改，请先保存或关闭"));
    }
    let slot = {
        let c = st.db.lock().unwrap();
        vm_library::workspace::open_session_draft(&drafts(st), &c, &id).map_err(open_err)?
    };
    let v = view(st, &id, &slot);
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
    if let Some(slot) = g.remove(&id) {
        // 明确放弃：删除草稿；正常关闭（已保存）草稿早已删除
        if discard && slot.dirty {
            drafts(&st).clear_session(&id, slot.autosave_sha.as_deref());
        }
    }
    Ok(())
}

/// 重连离线素材：核对流、时长和时间基，冲突交用户确认（返回差异，不自动替换）。
/// 第七轮 W5：规格不符（RECONNECT_MISMATCH）与库记录不符（RECONNECT_STALE）走同一个后端确认流程，都发一次性凭据；
/// `force` 仅为旧前端兼容保留，单凭它不能跨过确认。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn reconnect_media(
    st: St,
    id: String,
    expected_revision: u64,
    media_id: String,
    new_path: String,
    force: bool,
    confirm_replace: Option<bool>,
    confirm_token: Option<String>,
) -> R<ProjectView> {
    // 旧入口的裸 confirm_replace=true 不再越过核对：没有确认凭据就重新返回差异与新凭据
    let _ = confirm_replace;
    let tools = st.tools()?;
    reconnect_media_inner(&st, id, expected_revision, media_id, new_path, force, confirm_token, &|p: &Path| {
        vm_media::probe(tools, p).map_err(|e| AppError::new(e.code(), e.to_string()))
    })
}

/// 完整内容核对的进度（已读字节, 总字节）；界面在重连等待期间轮询
#[tauri::command]
pub fn reconnect_check_progress(st: St) -> (u64, u64) {
    *st.digest_progress.lock().unwrap()
}

/// 取消正在进行的完整内容核对（重连返回「已取消」，不做任何修改）
#[tauri::command]
pub fn cancel_reconnect_check(st: St) {
    st.digest_cancel.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// 用户确认重连时后端保存的一次性上下文。第七轮 W5：绑定工程、revision、素材、路径、旧库行（ID+版本）、
/// 候选完整身份与完整内容摘要、探测差异、库确认对象与时效。用一次即失效；超时 10 分钟失效；重启后自然失效（只在内存）。
pub struct PendingConfirm {
    pub project_id: String,
    pub revision: u64,
    pub media_id: String,
    pub path: String,
    /// 库记录不符时的确认对象（只有规格不符时为空）
    pub confirm: Option<vm_library::reconnect::Confirm>,
    /// 用户看到并接受的探测差异（为空表示规格一致）
    pub diffs: Vec<String>,
    pub candidate: vm_core::SourceIdent,
    pub digest: String,
    pub created: std::time::Instant,
}

static TOKEN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 重连确认凭据的有效期（第七轮 W5：10 分钟，超过即作废、按此刻的候选重新询问）
pub const CONFIRM_TTL: std::time::Duration = std::time::Duration::from_secs(600);

#[cfg(test)]
thread_local! {
    /// 仅测试：把单调时钟往后拨，验证凭据过期（不改产品路径；Instant 不能可靠地往前减）
    static CLOCK_SKEW: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(std::time::Duration::ZERO) };
}

fn mono_now() -> std::time::Instant {
    #[cfg(test)]
    {
        std::time::Instant::now() + CLOCK_SKEW.with(|c| c.get())
    }
    #[cfg(not(test))]
    {
        std::time::Instant::now()
    }
}

fn issue_token(st: &AppState, pc: PendingConfirm) -> String {
    let n = TOKEN_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let raw = format!("rc{:x}-{n}-{}", now_ms(), std::process::id());
    let token = format!("{raw}-{}", &vm_library::drafts::sha(format!("{raw}{}{}", pc.path, pc.digest).as_bytes())[..16]);
    st.confirms.lock().unwrap().insert(token.clone(), pc);
    token
}

/// 在数据库锁之外算候选文件的完整内容摘要（可取消、报告进度、全局限一个）
fn digest_candidate(st: &AppState, p: &Path, media_id: &str) -> R<(vm_core::SourceIdent, String)> {
    st.digest_cancel.store(false, std::sync::atomic::Ordering::SeqCst);
    *st.digest_progress.lock().unwrap() = (0, 0);
    let progress = |d: u64, t: u64| *st.digest_progress.lock().unwrap() = (d, t);
    let ctl = vm_library::identity::DigestCtl { cancel: Some(&st.digest_cancel), progress: Some(&progress) };
    vm_library::identity::full_digest(p, &ctl).map_err(|e| {
        let code = if e == vm_library::identity::DigestError::Cancelled { "CANCELLED" } else { codes::IO };
        AppError::new(code, e.message()).entity(media_id.to_string()).retryable()
    })
}

#[allow(clippy::too_many_arguments)]
pub fn reconnect_media_inner(
    st: &AppState,
    id: String,
    expected_revision: u64,
    media_id: String,
    new_path: String,
    force: bool,
    confirm_token: Option<String>,
    probe: &dyn Fn(&Path) -> Result<Probe, AppError>,
) -> R<ProjectView> {
    let _ = force; // 第七轮 W5：force 不再有效力，确认只认凭据
    {
        let g = st.projects.lock().unwrap();
        let slot = g.get(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        writable(slot, &id)?;
    }
    // 探测前后同一个候选：探测期间文件被换 → 不用这次探测结果
    let before = vm_library::identity::capture(Path::new(&new_path));
    let pr = probe(Path::new(&new_path))?;
    let after = vm_library::identity::capture(Path::new(&new_path));
    let Some(before) = before.filter(|b| Some(b) == after.as_ref()) else {
        return Err(AppError::new(codes::IO, "文件在核对期间发生了变化，未做任何修改，请重试").entity(media_id).retryable());
    };
    // 探测差异（与工程里的原素材比）
    let (old, cur_rev) = {
        let g = st.projects.lock().unwrap();
        let slot = g.get(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        (slot.session.project().media(&media_id).cloned().ok_or_else(|| invalid("素材不在工程里"))?, slot.session.revision())
    };
    let mut diffs: Vec<String> = Vec::new();
    if pr.video.time_base != old.time_base {
        diffs.push("时间基不同".into());
    }
    if pr.video.duration_pts != old.duration_pts {
        diffs.push("时长不同".into());
    }
    if (pr.video.width, pr.video.height) != (old.width, old.height) {
        diffs.push("分辨率不同".into());
    }
    // 凭据：取出即作废（无论之后成功与否）
    let pc = confirm_token.as_ref().and_then(|tok| st.confirms.lock().unwrap().remove(tok));
    let lib_needs = vm_library::reconnect::needs_confirm(&st.db.lock().unwrap(), &new_path);
    // 高风险（有凭据要核对、规格不符、库记录不符）才在锁外算完整内容摘要；日常重连只用快速指纹
    let digest =
        if pc.is_some() || !diffs.is_empty() || lib_needs { Some(digest_candidate(st, Path::new(&new_path), &media_id)?) } else { None };
    if let Some((di, _)) = &digest {
        if *di != before {
            return Err(AppError::new(codes::IO, "文件在核对期间发生了变化，未做任何修改，请重试").entity(media_id).retryable());
        }
    }
    let dh = digest.as_ref().map(|d| d.1.clone()).unwrap_or_default();
    // 凭据有效：同工程、同 revision、同素材、同路径、未过期、同一个候选（完整身份 + 完整摘要）、同样的探测差异
    let valid = pc.filter(|pc| {
        pc.project_id == id
            && pc.revision == expected_revision
            && pc.media_id == media_id
            && pc.path == new_path
            && mono_now().saturating_duration_since(pc.created) < CONFIRM_TTL
            && pc.candidate == before
            && pc.digest == dh
            && pc.diffs == diffs
    });
    if expected_revision != cur_rev {
        return Err(AppError::new(codes::STALE_REVISION, "工程又有新的修改，请再试一次").entity(id));
    }
    if confirm_token.is_some() && valid.is_none() {
        // 带了凭据却证明不了是同一个确认（过期、用过、重启后、跨工程/素材、候选或差异或库记录变了）：
        // 不能当作「不需要确认」继续执行，按此刻的候选重新询问，拒绝无副作用
        let ctl = vm_library::reconnect::Ctl { digest: None, precomputed: digest.clone() };
        let cf = vm_library::reconnect::current_confirm(&st.db.lock().unwrap(), &new_path, &ctl).map_err(|e| match e {
            vm_library::reconnect::TargetError::Unreadable(m) => AppError::new(codes::IO, m).entity(media_id.clone()).retryable(),
            other => AppError::new(codes::IO, format!("{other:?}")).retryable(),
        })?;
        let lib = cf.kind != "new" && cf.kind != "current";
        let token = issue_token(
            st,
            PendingConfirm {
                project_id: id.clone(),
                revision: expected_revision,
                media_id: media_id.clone(),
                path: new_path.clone(),
                confirm: Some(cf.clone()),
                diffs: diffs.clone(),
                candidate: before.clone(),
                digest: dh.clone(),
                created: mono_now(),
            },
        );
        let mut why = vec!["刚才的确认已不适用（文件、素材库记录或工程在确认之后有变化）".to_string()];
        if !diffs.is_empty() {
            why.push(format!("新文件与原素材不一致：{}", diffs.join("、")));
        }
        if lib {
            why.push("素材库里这个路径记录的是另一个文件或旧内容".into());
        }
        return Err(AppError {
            code: if diffs.is_empty() { "RECONNECT_STALE".into() } else { "RECONNECT_MISMATCH".into() },
            message: format!("{}。请核对磁盘上现在的这个文件后再确认", why.join("；")),
            entity_id: Some(media_id),
            retryable: true,
            details: json!({ "clip_id": cf.clip_id, "confirm_token": token, "candidate": before, "diffs": diffs }),
        });
    }
    if !diffs.is_empty() && valid.is_none() {
        // 规格不符：发凭据，等用户就「这一个候选、这些差异」确认
        let token = issue_token(
            st,
            PendingConfirm {
                project_id: id.clone(),
                revision: expected_revision,
                media_id: media_id.clone(),
                path: new_path.clone(),
                confirm: None,
                diffs: diffs.clone(),
                candidate: before.clone(),
                digest: dh.clone(),
                created: mono_now(),
            },
        );
        return Err(AppError {
            code: "RECONNECT_MISMATCH".into(),
            message: format!("新文件与原素材不一致：{}", diffs.join("、")),
            entity_id: Some(media_id),
            retryable: true,
            details: json!({ "diffs": diffs, "confirm_token": token, "candidate": before }),
        });
    }
    let lib_confirm = valid.as_ref().and_then(|v| v.confirm.clone());
    let mut g = st.projects.lock().unwrap();
    let slot = g.get_mut(&id).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
    writable(slot, &id)?;
    if slot.session.revision() != expected_revision {
        return Err(AppError::new(codes::STALE_REVISION, "工程又有新的修改，请再试一次").entity(id));
    }
    let m = pr.to_media_ref(&media_id, &new_path);
    // 每个引用它的片段按时间换算到新文件；任何一段落在新文件范围外 → 拒绝（不截断，不登记）
    let mut ranges = Vec::new();
    let mut bad = Vec::new();
    for s in slot.session.project().timeline.iter().filter(|s| s.media_id == media_id) {
        match vm_core::edit::rescale_range(&old, &m, s.in_pts, s.out_pts) {
            Some((a, b)) => ranges.push(vm_core::edit::RangeFix { segment_id: s.id.clone(), in_pts: a, out_pts: b }),
            None => bad.push(s.id.clone()),
        }
    }
    if !bad.is_empty() {
        return Err(
            AppError::new(codes::INVALID, format!("新文件的时间范围覆盖不了工程里的 {} 个片段，未做任何修改", bad.len())).entity(media_id)
        );
    }
    // 第七轮 W4：工程编辑先在待提交副本上准备；只有最外层保存点确认提交成功，才一次性交付内存会话（含撤销栈）、通知与缓存。
    // 闭包失败、RELEASE/COMMIT 失败 → 库撤销、会话原样；连接状态无法确认 → 隔离这条连接并从已提交状态重新打开。
    let edit_err: std::cell::RefCell<Option<AppError>> = std::cell::RefCell::new(None);
    let staged: std::cell::RefCell<Option<EditSession>> = std::cell::RefCell::new(None);
    let ctl = vm_library::reconnect::Ctl { digest: None, precomputed: digest.clone() };
    let target = {
        let mut c = st.db.lock().unwrap();
        let r = vm_library::reconnect::resolve_target_ctl(&c, &new_path, lib_confirm.as_ref(), &ctl, |t| {
            if t.ident.is_some() && vm_library::identity::capture(Path::new(&new_path)).as_ref() != Some(&before) {
                return Err(vm_library::reconnect::TargetError::Unreadable("文件在登记过程中发生变化".into()));
            }
            let mut mm = m.clone();
            mm.clip_id = Some(t.clip_id.clone());
            mm.media_version = Some(t.media_version);
            mm.ident = t.ident.clone();
            let mut next = slot.session.clone();
            match next.apply(expected_revision, &Edit::Reconnect { media: mm, ranges: ranges.clone() }) {
                Ok(_) => {
                    *staged.borrow_mut() = Some(next);
                    Ok(())
                }
                Err(e) => {
                    *edit_err.borrow_mut() = Some(AppError::new(e.code(), e.to_string()));
                    Err(vm_library::reconnect::TargetError::Db("工程编辑未能应用".into()))
                }
            }
        });
        if matches!(r, Err(vm_library::reconnect::TargetError::DbUnsettled(_))) || !c.is_autocommit() {
            // 隔离：丢弃悬在事务里的连接，从已提交状态重新打开
            if let Some(path) = c.path().map(PathBuf::from) {
                match vm_library::db::open(&path) {
                    Ok(fresh) => *c = fresh,
                    Err(e) => return Err(AppError::new(codes::IO, format!("素材库连接异常且无法重新打开：{e}")).retryable()),
                }
            }
        }
        r
    };
    let t = match target {
        Ok(t) => t,
        Err(_) if edit_err.borrow().is_some() => return Err(edit_err.into_inner().unwrap()),
        Err(vm_library::reconnect::TargetError::Stale { clip_id, reason, confirm }) => {
            // 库记录不符：发凭据（带上用户已接受的规格差异），等用户就这一个候选确认
            let token = issue_token(
                st,
                PendingConfirm {
                    project_id: id.clone(),
                    revision: expected_revision,
                    media_id: media_id.clone(),
                    path: new_path.clone(),
                    confirm: Some((*confirm).clone()),
                    diffs: diffs.clone(),
                    candidate: before.clone(),
                    digest: confirm.content_sha256.clone().unwrap_or_else(|| dh.clone()),
                    created: mono_now(),
                },
            );
            return Err(AppError {
                code: "RECONNECT_STALE".into(),
                message: reason,
                entity_id: Some(media_id),
                retryable: true,
                details: json!({ "clip_id": clip_id, "confirm_token": token, "candidate": confirm.candidate }),
            });
        }
        Err(vm_library::reconnect::TargetError::Unreadable(e)) => {
            return Err(AppError::new(codes::IO, format!("读不到这个文件（{e}），未做任何修改")).entity(media_id).retryable())
        }
        Err(vm_library::reconnect::TargetError::Db(e)) | Err(vm_library::reconnect::TargetError::DbUnsettled(e)) => {
            return Err(AppError::new(codes::IO, format!("素材库写入失败：{e}")).retryable())
        }
    };
    let _ = &t;
    // 提交已确认：一次性交付内存会话、撤销记录与通知
    if let Some(next) = staged.into_inner() {
        slot.session = next;
    }
    slot.dirty = true;
    slot.autosave_error = autosave(st, slot).err();
    // 库已变化：检索索引在提交成功后刷新
    st.index_dirty.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(view(st, &id, slot))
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
    draft_template_inner(&st, req)
}

pub fn draft_template_inner(st: &AppState, req: DraftReq) -> R<DraftView> {
    let t = vm_core::template::builtin_templates().into_iter().find(|t| t.id == req.template_id).ok_or_else(|| invalid("模板不存在"))?;
    let (_, idx) = st.index();
    let mut cands = Vec::new();
    for (i, cid) in req.clip_ids.iter().enumerate() {
        let Some(sum) = idx.iter().find(|c| &c.id == cid) else { continue };
        let m = match media_ref_for(st, cid, &format!("m{}", i + 1)) {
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
    let mut slot = ProjectSlot::new(EditSession::new(d.project.clone()), None, true);
    if !d.project.timeline.is_empty() {
        slot.autosave_error = autosave(st, &mut slot).err();
    }
    let pv = view(st, &id, &slot);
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
    /// 单片：画幅选择（原始比例 / 16:9 拉伸）。给出时画布由 Rust 按源几何统一计算，忽略 width。
    pub aspect: Option<AspectPreset>,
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
    plan_export_inner(&st, req)
}

/// 导出计划（命令层可测入口）：源文件核对 → 计划 → 记下工程 revision（进入任务记录，供导出链路追溯）
pub fn plan_export_inner(st: &AppState, req: PlanReq) -> R<PlanView> {
    let mut revision = None;
    let (project, name) = if let Some(pid) = &req.project_id {
        let g = st.projects.lock().unwrap();
        let slot = g.get(pid).ok_or_else(|| AppError::new(codes::NOT_FOUND, "工程未打开"))?;
        let p = slot.session.project().clone();
        revision = Some(slot.session.revision());
        let n = p.name.clone().unwrap_or_else(|| "集锦".into());
        (p, n)
    } else {
        let cid = req.clip_id.clone().ok_or_else(|| invalid("缺少素材"))?;
        let m = media_ref_for(st, &cid, "m1")?;
        let inp = req.in_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.start_pts);
        let outp = req.out_pts.as_deref().and_then(|s| s.parse().ok()).unwrap_or(m.end_pts());
        let canvas = match (req.aspect, req.width, req.height) {
            (Some(a), _, h) => canvas_for(&m.geometry(), a, h),
            (None, Some(w), Some(h)) => Canvas::new(w, h).map_err(|e| invalid(e.to_string()))?,
            _ => default_canvas(&m.geometry(), AspectPreset::Wide16x9).0,
        };
        let mut out = OutputSpec::default_for(canvas);
        out.fps = Rational::int(req.fps.unwrap_or(60));
        // 原始比例：整段保持源像素比例（contain 与 stretch 在同比例画布上等价，取 contain 防止误差导致的轻微变形）
        let fit = if req.aspect == Some(AspectPreset::Original) { Fit::Contain } else { req.fit.unwrap_or(Fit::Stretch) };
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
                fit,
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
    // 源文件核对（只看时间线实际用到的素材）：离线、同路径已换成另一个文件、或内容已更新 → 拒绝导出
    let changed = changed_media(st, &project);
    let used = used_media(&project);
    for m in project.media.iter().filter(|m| used.contains(&m.id)) {
        if !Path::new(&m.path).is_file() {
            return Err(
                AppError::new(codes::SOURCE_OFFLINE, format!("素材离线：{}", vm_library::paths::file_name(&m.path))).entity(m.id.clone())
            );
        }
        if changed.contains(&m.id) {
            return Err(AppError::new(
                codes::OUTPUT_CHANGED,
                format!("素材已被替换或内容已更新：{}，请在工程里重新连接核对", vm_library::paths::file_name(&m.path)),
            )
            .entity(m.id.clone()));
        }
    }
    let guards = export_guards(st, &project)?;
    if let Err((mid, e)) = vm_library::identity::check_all(&guards) {
        return Err(guard_error(&project, &mid, &e));
    }
    let plan = RenderPlan::compile(&project).map_err(|e| invalid(e.to_string()))?;
    let enc = encoder_choice(st);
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
    st.plans.lock().unwrap().insert(plan_id, (plan, guards, project, revision));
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
    queue_export_inner(&st, req)
}

/// 入队（命令层可测入口）：持久化的请求带 trace（工程 ID、revision、计划 ID），任务结果再补 job_id、源身份、编码参数、耗时与成片校验
pub fn queue_export_inner(st: &AppState, req: QueueReq) -> R<String> {
    let (plan, guards, project, revision) = st
        .plans
        .lock()
        .unwrap()
        .get(&req.plan_id)
        .cloned()
        .ok_or_else(|| AppError::new(codes::STALE_REVISION, "导出计划已过期，请重新核对"))?;
    // 入队前再核对一次（计划之后、入队之前被替换）
    if let Err((mid, e)) = vm_library::identity::check_all(&guards) {
        return Err(guard_error(&project, &mid, &e));
    }
    let enc = match &req.encoder {
        Some(n) => vm_media::encoders::ALL.into_iter().find(|e| e.ffmpeg_name() == n),
        None => encoder_choice(st),
    }
    .ok_or_else(|| AppError::new(codes::NO_ENCODER, "没有可用的编码器（显卡和系统编码器都不可用）"))?;
    {
        let c = st.db.lock().unwrap();
        let _ = db::set_pref(&c, "export_dir", &req.out_dir);
    }
    st.queue.enqueue(
        "export",
        {
            let r = json!({"schema": vm_library::identity::EXPORT_REQUEST_SCHEMA, "plan": plan, "guards": guards, "out_dir": req.out_dir, "name": req.name, "encoder": enc,
                "trace": {"project_id": project.id, "revision": revision, "plan_id": req.plan_id, "request_id": req.request_id}});
            // 入队前用与重试、后台开始读相同的规则自检：来源必须与计划一一对应
            vm_library::identity::validate_export_request(&r).map_err(|e| AppError::new(codes::INVALID, e.message()))?;
            r
        },
        Some(format!("export:{}", req.request_id)),
    )
}

#[tauri::command]
pub fn list_jobs(st: St) -> Vec<vm_jobs::JobSnapshot> {
    st.queue.list().into_iter().filter(|j| j.kind == "export" || !j.state.is_terminal()).take(50).collect()
}

#[tauri::command]
pub fn cancel_job(st: St, id: String) -> R<vm_jobs::JobSnapshot> {
    cancel_job_inner(&st, id)
}

pub fn cancel_job_inner(st: &AppState, id: String) -> R<vm_jobs::JobSnapshot> {
    st.queue.cancel(&id)
}

#[tauri::command]
pub fn retry_job(st: St, id: String) -> R<String> {
    retry_job_inner(&st, id)
}

pub fn retry_job_inner(st: &AppState, id: String) -> R<String> {
    // 导出任务：持久化的请求必须能证明素材来源（格式版本、guards 与计划一一对应），否则不重试，
    // 提示重新选择素材并重新生成计划。不重新采集当前文件的身份来冒充原素材。
    if let Some(j) = st.queue.get(&id) {
        if j.kind == "export" {
            if let Err(e) = vm_library::identity::validate_export_request(&j.request) {
                return Err(AppError {
                    code: "RETRY_BLOCKED".into(),
                    message: e.message(),
                    entity_id: Some(id),
                    retryable: false,
                    details: json!(null),
                });
            }
        }
    }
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

/// 第七轮 D：最小化挂起的逐步记录（系统调用、异步结果、计数）与前端还原检查记录。只在调用时读取，不进启动路径。
#[tauri::command]
pub fn memtrim_status() -> Value {
    crate::memtrim::status()
}

/// 第七轮 D：前端在窗口还原后上报一次检查（滚动、选区、声音、进度、草稿、队列、恢复到可交互的耗时）
#[tauri::command]
pub fn report_resume(record: Value) {
    crate::memtrim::report_resume(record)
}

#[tauri::command]
pub fn exit_app(app: tauri::AppHandle) {
    app.exit(0);
}

// ------------------------------------------------------------------ 命令层实测（第六轮 V1～V3）
// 不起窗口：直接构造应用状态，调用桌面命令实际执行的同一函数（save_project_inner、open_autosave_inner、
// reconnect_media_inner）。真实临时目录、真实 SQLite；探测用固定结果代替 ffprobe（核对的是登记与确认）。
// 第七轮批次 3：应用级导出链路（C）与工作台贯通矩阵（B）。模块名以 tests 开头，CI 的 `commands::tests` 过滤器会一并运行并逐条计数。
#[cfg(test)]
#[path = "commands_tests_b.rs"]
mod tests_b;
#[cfg(test)]
#[path = "commands_tests_c.rs"]
mod tests_c;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Paths;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::{Mutex, RwLock};

    pub(super) fn state(dir: &Path) -> AppState {
        let conn = vm_library::db::open(&dir.join("library.db")).unwrap();
        AppState {
            db: Mutex::new(conn),
            index: RwLock::new((0, Arc::new(Vec::new()))),
            index_dirty: AtomicU64::new(0),
            media: RwLock::new(Default::default()),
            media_stats: Mutex::new(Default::default()),
            projects: Mutex::new(Default::default()),
            imports: Mutex::new(Default::default()),
            plans: Mutex::new(Default::default()),
            queue: vm_jobs::Queue::new(None, None),
            tools: None,
            tools_error: None,
            encoders: Mutex::new(None),
            paths: Paths {
                data: dir.join("data"),
                cache: dir.join("cache"),
                projects: dir.join("工程"),
                exports: dir.join("exports"),
                shots: dir.join("shots"),
                logs: dir.join("logs"),
            },
            thumb_sem: Arc::new((Mutex::new(0), std::sync::Condvar::new())),
            playing: AtomicBool::new(false),
            confirms: Mutex::new(Default::default()),
            digest_cancel: AtomicBool::new(false),
            digest_progress: Mutex::new((0, 0)),
        }
    }

    pub(super) fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vmcmd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    pub(super) const SAMPLE: &str = include_str!("../../tests/fixtures/valmoments/three-clips.vmproj.json");

    #[test]
    fn cmd_v1_restored_draft_does_not_overwrite_other_project() {
        let d = tmp("v1");
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let path = d.join("工程 A.vmproj");
        // 会话一：保存 A，编辑成 C（自动保存），崩溃
        let c = {
            let st = state(&d);
            st.projects.lock().unwrap().insert(a.id.clone(), ProjectSlot::new(EditSession::new(a.clone()), None, true));
            save_project_inner(&st, a.id.clone(), Some(path.to_string_lossy().to_string()), None).unwrap();
            let mut g = st.projects.lock().unwrap();
            let slot = g.get_mut(&a.id).unwrap();
            let r = slot.session.revision();
            slot.session.apply(r, &Edit::Remove { segment_id: "seg-3".into() }).unwrap();
            slot.dirty = true;
            autosave(&st, slot).unwrap();
            slot.session.project().clone()
        };
        // 原路径换成另一个工程 B
        let mut b = a.clone();
        b.id = "cmd-v1-b".into();
        std::fs::write(&path, b.to_json_pretty()).unwrap();
        let before = std::fs::read(&path).unwrap();
        // 重启：找回草稿 → 冲突，不绑定原路径；保存（按钮/快捷键 = 不带路径）与指定原路径都被拒绝
        let st = state(&d);
        let v = open_autosave_inner(&st, a.id.clone()).unwrap();
        assert!(v.conflict.is_some() && v.path.is_none(), "{:?}", v.conflict);
        assert_eq!(v.project, c);
        let e1 = save_project_inner(&st, a.id.clone(), None, Some(v.revision)).unwrap_err();
        let e2 = save_project_inner(&st, a.id.clone(), Some(path.to_string_lossy().to_string()), None).unwrap_err();
        assert_eq!((e1.code.as_str(), e2.code.as_str()), ("SAVE_CONFLICT", "SAVE_CONFLICT"));
        assert_eq!(std::fs::read(&path).unwrap(), before, "B 原字节不变");
        // 另存为新工程：成功，B 不变
        let copy = {
            let g = st.projects.lock().unwrap();
            vm_library::workspace::save_as_copy(g.get(&a.id).unwrap(), "cmd-v1-copy", "副本")
        };
        st.projects.lock().unwrap().insert("cmd-v1-copy".into(), copy);
        let nv = save_project_inner(&st, "cmd-v1-copy".into(), None, None).unwrap();
        assert!(!nv.dirty && nv.path.is_some());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // 同 ID、未被改动的对照：正常保存
        let d2 = tmp("v1ok");
        let p2 = d2.join("A.vmproj");
        {
            let st = state(&d2);
            st.projects.lock().unwrap().insert(a.id.clone(), ProjectSlot::new(EditSession::new(a.clone()), None, true));
            save_project_inner(&st, a.id.clone(), Some(p2.to_string_lossy().to_string()), None).unwrap();
            let mut g = st.projects.lock().unwrap();
            let slot = g.get_mut(&a.id).unwrap();
            let r = slot.session.revision();
            slot.session.apply(r, &Edit::Remove { segment_id: "seg-3".into() }).unwrap();
            slot.dirty = true;
            autosave(&st, slot).unwrap();
        }
        let st = state(&d2);
        let v = open_autosave_inner(&st, a.id.clone()).unwrap();
        assert!(v.conflict.is_none() && v.path.is_some());
        let s = save_project_inner(&st, a.id.clone(), None, Some(v.revision)).unwrap();
        assert!(!s.dirty);
        assert_eq!(ProjectV1::from_json(&std::fs::read_to_string(&p2).unwrap()).unwrap(), c);
    }

    fn probe_for(m: &vm_core::project::MediaRef, size: u64) -> Probe {
        Probe {
            container: "mov,mp4".into(),
            duration_sec: None,
            size,
            video: vm_media::probe::VideoInfo {
                index: 0,
                codec: "h264".into(),
                profile: "High".into(),
                width: m.width,
                height: m.height,
                sar: m.sar,
                rotation: 0,
                time_base: m.time_base,
                start_pts: m.start_pts,
                duration_pts: m.duration_pts,
                avg_fps: m.fps,
                r_fps: m.fps,
                pix_fmt: "yuv420p".into(),
                color_transfer: String::new(),
                nb_frames: None,
            },
            audio: None,
            audio_offset_sec: None,
        }
    }

    fn body(seed: u8) -> Vec<u8> {
        (0..300_000u32).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    fn clips_dump(st: &AppState) -> Vec<String> {
        let c = st.db.lock().unwrap();
        let mut q = c.prepare("SELECT id, path_key, status, IFNULL(superseded_by,'') FROM clips ORDER BY id").unwrap();
        let v = q
            .query_map([], |r| {
                Ok(format!("{}|{}|{}|{}", r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
            })
            .unwrap()
            .flatten()
            .collect();
        v
    }

    #[test]
    fn cmd_v2_v3_reconnect_token_and_rollback() {
        let d = tmp("v3");
        let st = state(&d);
        let f = d.join("lib").join("a.mp4");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, body(1)).unwrap();
        let fp = f.to_string_lossy().to_string();
        // 库里先有 A
        let old = {
            let c = st.db.lock().unwrap();
            vm_library::reconnect::resolve_target(&c, &fp, None).unwrap().clip_id
        };
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.media.iter_mut().for_each(|m| m.clip_id = None);
        let m0 = p.media("a").unwrap().clone();
        let pid = p.id.clone();
        st.projects.lock().unwrap().insert(pid.clone(), ProjectSlot::new(EditSession::new(p), None, true));
        let rev = || st.projects.lock().unwrap().get(&pid).unwrap().session.revision();
        let pr = probe_for(&m0, 300_000);
        let probe = |_: &Path| Ok(pr.clone());
        // 路径换成 B：不带凭据 → STALE，给出凭据；库与工程不变
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, body(9)).unwrap();
        let before = clips_dump(&st);
        let r0 = rev();
        let e = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, None, &probe).unwrap_err();
        assert_eq!(e.code, "RECONNECT_STALE");
        let t_b = e.details["confirm_token"].as_str().unwrap().to_string();
        assert_eq!((clips_dump(&st), rev()), (before.clone(), r0));
        // 确认 B 期间换成 C：带 B 的凭据 → 再次 STALE（新凭据），库不变；B 的凭据已作废
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, body(33)).unwrap();
        let e = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, Some(t_b.clone()), &probe).unwrap_err();
        assert_eq!(e.code, "RECONNECT_STALE");
        let t_c = e.details["confirm_token"].as_str().unwrap().to_string();
        assert_ne!(t_b, t_c);
        assert_eq!((clips_dump(&st), rev()), (before.clone(), r0));
        // 跨工程、跨素材使用凭据 → 作废并重新询问
        let e = reconnect_media_inner(&st, pid.clone(), r0, "b".into(), fp.clone(), false, Some(t_c.clone()), &probe).unwrap_err();
        assert!(["RECONNECT_STALE", "INVALID", "RECONNECT_MISMATCH"].contains(&e.code.as_str()), "{}", e.code);
        assert_eq!(clips_dump(&st), before);
        let e = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, None, &probe).unwrap_err();
        let t_c = e.details["confirm_token"].as_str().unwrap().to_string();
        // 登记失败（数据库触发器）→ 库与工程都不变（同一保存点）
        st.db
            .lock()
            .unwrap()
            .execute_batch("CREATE TEMP TRIGGER cmd_v2 BEFORE INSERT ON clips BEGIN SELECT RAISE(ABORT, 'cmd_v2'); END;")
            .unwrap();
        let e = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, Some(t_c), &probe).unwrap_err();
        assert!(e.message.contains("cmd_v2"), "{}", e.message);
        assert_eq!((clips_dump(&st), rev()), (before.clone(), r0));
        assert!(st.projects.lock().unwrap().get(&pid).unwrap().session.project().media("a").unwrap().clip_id.is_none());
        st.db.lock().unwrap().execute_batch("DROP TRIGGER cmd_v2").unwrap();
        // 合法确认一次成功：原记录让位并指向新记录，工程指向 C 的新记录，一次撤销步骤
        let e = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, None, &probe).unwrap_err();
        let tok = e.details["confirm_token"].as_str().unwrap().to_string();
        let v = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, Some(tok.clone()), &probe).unwrap();
        assert_eq!(v.revision, r0 + 1);
        let nid = v.project.media("a").unwrap().clip_id.clone().unwrap();
        assert_ne!(nid, old);
        let sup: Option<String> =
            st.db.lock().unwrap().query_row("SELECT superseded_by FROM clips WHERE id=?1", params![old], |r| r.get(0)).unwrap();
        assert_eq!(sup.as_deref(), Some(nid.as_str()));
        // 凭据重放：已用过 → 不再适用（此刻库已一致，不新增记录）
        let n0 = clips_dump(&st).len();
        let _ = reconnect_media_inner(&st, pid.clone(), v.revision, "a".into(), fp.clone(), false, Some(tok), &probe);
        assert_eq!(clips_dump(&st).len(), n0);
    }

    // ---------------- 第六轮审核包 repro/w6-reconnect.rs 原样并入（第七轮 W4/W5 命令层修前失败用例）
    // Drop inside src-tauri/src/commands.rs::tests. Temp-file SQLite, synthetic bytes, deterministic probe.
    fn review6_rc(kind: &str) {
        let d = tmp(&format!("review6-{kind}"));
        let st = state(&d);
        let f = d.join("lib").join("a.mp4");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let put = |n| std::fs::write(&f, body(n)).unwrap();
        let fp = f.to_string_lossy().to_string();
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.media.iter_mut().for_each(|m| m.clip_id = None);
        let mut pr = probe_for(p.media("a").unwrap(), 300_000);
        if kind == "force" {
            pr.video.width += 16;
        }
        let probe = |_: &Path| Ok(pr.clone());
        let pid = p.id.clone();
        st.projects.lock().unwrap().insert(pid.clone(), ProjectSlot::new(EditSession::new(p), None, true));
        let rev = || st.projects.lock().unwrap().get(&pid).unwrap().session.revision();
        let r0 = rev();
        let call = |force, token| reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), force, token, &probe);
        let mut token = None;
        if kind == "refresh" {
            put(1);
            vm_library::reconnect::resolve_target(&st.db.lock().unwrap(), &fp, None).unwrap();
            std::fs::remove_file(&f).unwrap();
            put(2);
            let e = call(false, None).unwrap_err();
            assert_eq!(e.code, "RECONNECT_STALE");
            token = Some(e.details["confirm_token"].as_str().unwrap().to_owned());
            // While B is pending, an independent action has already indexed C.
            std::fs::remove_file(&f).unwrap();
            put(3);
            let c = st.db.lock().unwrap();
            let cf = match vm_library::reconnect::resolve_target(&c, &fp, None) {
                Err(vm_library::reconnect::TargetError::Stale { confirm, .. }) => confirm,
                _ => panic!("C must differ from A"),
            };
            vm_library::reconnect::resolve_target(&c, &fp, Some(&cf)).unwrap();
        } else {
            put(2);
            if kind == "force" {
                let e = call(false, None).unwrap_err();
                assert_eq!(e.code, "RECONNECT_MISMATCH");
                std::fs::remove_file(&f).unwrap();
                put(3);
            }
            if kind == "release" {
                let c = st.db.lock().unwrap();
                assert!(c.is_autocommit());
                c.execute_batch(
                    "PRAGMA foreign_keys = ON;
                    CREATE TABLE review6_parent(id INTEGER PRIMARY KEY);
                    CREATE TABLE review6_child(pid INTEGER REFERENCES review6_parent(id) DEFERRABLE INITIALLY DEFERRED);
                    CREATE TRIGGER review6_late AFTER INSERT ON clips BEGIN
                    INSERT INTO review6_child(pid) VALUES(1); END;",
                )
                .unwrap();
            }
        }
        let before = clips_dump(&st);
        let out = call(kind == "force", token);
        let committed = st.db.lock().unwrap().is_autocommit();
        let after = clips_dump(&st);
        let r1 = rev();
        let error = out.as_ref().err().map(|e| (e.code.clone(), e.message.clone()));
        if kind == "control" {
            assert!(out.is_ok() && r1 > r0 && committed && after.len() == 1);
        } else {
            assert!(
                out.is_err() && committed && r0 == r1 && before == after,
                "{kind} error={error:?}, autocommit={committed}, revision={r0}->{r1}, clips={}->{}, unchanged={}",
                before.len(),
                after.len(),
                before == after
            );
        }
    }
    #[test]
    fn review6_rc_good_control() {
        review6_rc("control");
    }
    #[test]
    fn review6_rc_release_failure() {
        review6_rc("release");
    }
    #[test]
    fn review6_rc_indexed_during_prompt() {
        review6_rc("refresh");
    }
    #[test]
    fn review6_rc_mismatch_swapped() {
        review6_rc("force");
    }

    // ================= 第七轮 W1–W5 桌面命令层（调用 *_inner 命令实现、真实临时文件与 SQLite，不起窗口）
    pub(super) fn cmd_edit_autosave(st: &AppState, id: &str, e: Edit) {
        let mut g = st.projects.lock().unwrap();
        let slot = g.get_mut(id).unwrap();
        let r = slot.session.revision();
        slot.session.apply(r, &e).unwrap();
        slot.dirty = true;
        autosave(st, slot).unwrap();
    }

    pub(super) fn cmd_view(st: &AppState, id: &str) -> ProjectView {
        let g = st.projects.lock().unwrap();
        view(st, id, g.get(id).unwrap())
    }

    /// 会话一：保存 A，编辑成 C（自动保存），崩溃。返回 (A, C, 工程路径)
    pub(super) fn cmd_crash_with_c(d: &Path) -> (ProjectV1, ProjectV1, PathBuf) {
        let a = ProjectV1::from_json(SAMPLE).unwrap();
        let path = d.join("工程 A.vmproj");
        let st = state(d);
        st.projects.lock().unwrap().insert(a.id.clone(), ProjectSlot::new(EditSession::new(a.clone()), None, true));
        save_project_inner(&st, a.id.clone(), Some(path.to_string_lossy().to_string()), None).unwrap();
        cmd_edit_autosave(&st, &a.id, Edit::Remove { segment_id: "seg-3".into() });
        let c = cmd_view(&st, &a.id).project;
        (a, c, path)
    }

    #[test]
    fn cmd_w1_open_pending_and_in_memory_restore_never_overwrite_changed_base() {
        let d = tmp("w1");
        let (a, c, path) = cmd_crash_with_c(&d);
        let mut x = a.clone();
        x.name = Some("外部程序改过（同 ID）".into());
        std::fs::write(&path, x.to_json_pretty()).unwrap();
        let before = std::fs::read(&path).unwrap();
        // 入口一：普通打开 → 提示说明来源不可靠 → 恢复 → 保存被拒绝
        let st = state(&d);
        let v = open_project_inner(&st, path.to_string_lossy().to_string()).unwrap();
        let rec = v.recovery.clone().unwrap();
        assert!(rec.source_conflict.is_some(), "{rec:?}");
        let v = resolve_recovery_inner(&st, a.id.clone(), "restore".into(), Some(v.revision)).unwrap();
        assert_eq!(v.project, c);
        assert!(v.conflict.is_some());
        let e = save_project_inner(&st, a.id.clone(), None, Some(v.revision)).unwrap_err();
        assert_eq!(e.code, "SAVE_CONFLICT");
        let e = save_project_inner(&st, a.id.clone(), Some(path.to_string_lossy().to_string()), None).unwrap_err();
        assert_eq!(e.code, "SAVE_CONFLICT");
        assert_eq!(std::fs::read(&path).unwrap(), before, "原字节不变");
        // 入口三：工程已在内存时从列表进入同一份草稿 → 提示同样标出来源不可靠
        let key = drafts(&st).list_pending().into_iter().find(|p| p.project_id == a.id).expect("冲突恢复不消费草稿").key;
        let v = reopen_pending_inner(&st, key.clone()).unwrap();
        assert!(v.recovery.as_ref().unwrap().source_conflict.is_some());
        // 另存为新工程：可重开，原文件不变
        let copy = {
            let g = st.projects.lock().unwrap();
            vm_library::workspace::save_as_copy(g.get(&a.id).unwrap(), "cmd-w1-copy", "副本")
        };
        st.projects.lock().unwrap().insert("cmd-w1-copy".into(), copy);
        let nv = save_project_inner(&st, "cmd-w1-copy".into(), None, None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let re = state(&d);
        assert_eq!(open_project_inner(&re, nv.path.unwrap()).unwrap().project.timeline, c.timeline);
        // 入口二：重启后从待恢复列表重开 → 恢复 → 保存被拒绝
        let st = state(&d);
        let v = reopen_pending_inner(&st, key).unwrap();
        assert!(v.recovery.as_ref().unwrap().source_conflict.is_some());
        let v = resolve_recovery_inner(&st, a.id.clone(), "restore".into(), Some(v.revision)).unwrap();
        assert!(v.conflict.is_some());
        assert_eq!(save_project_inner(&st, a.id.clone(), None, None).unwrap_err().code, "SAVE_CONFLICT");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // 对照：磁盘未变 → 同样三步正常保存
        let d2 = tmp("w1ok");
        let (a2, c2, p2) = cmd_crash_with_c(&d2);
        let st = state(&d2);
        let v = open_project_inner(&st, p2.to_string_lossy().to_string()).unwrap();
        assert!(v.recovery.as_ref().unwrap().source_conflict.is_none());
        let v = resolve_recovery_inner(&st, a2.id.clone(), "restore".into(), Some(v.revision)).unwrap();
        assert!(v.conflict.is_none());
        let s = save_project_inner(&st, a2.id.clone(), None, Some(v.revision)).unwrap();
        assert!(!s.dirty);
        assert_eq!(ProjectV1::from_json(&std::fs::read_to_string(&p2).unwrap()).unwrap(), c2);
    }

    #[test]
    fn cmd_w3_save_not_restored_is_reported_and_retry_succeeds() {
        use vm_library::workspace::{FAIL_AFTER_WRITE, FAIL_ROLLBACK};
        let d = tmp("w3");
        let (a, c, path) = cmd_crash_with_c(&d);
        let st = state(&d);
        let v = open_autosave_inner(&st, a.id.clone()).unwrap();
        assert!(v.conflict.is_none());
        let before = std::fs::read(&path).unwrap();
        FAIL_AFTER_WRITE.with(|f| f.set(true));
        FAIL_ROLLBACK.with(|f| f.set(true));
        let e = save_project_inner(&st, a.id.clone(), None, None).unwrap_err();
        FAIL_AFTER_WRITE.with(|f| f.set(false));
        FAIL_ROLLBACK.with(|f| f.set(false));
        assert_eq!(e.code, "SAVE_NOT_RESTORED");
        assert!(e.message.contains("文件未还原") && !e.message.contains("已恢复原状"), "{}", e.message);
        let v = cmd_view(&st, &a.id);
        assert!(v.save_issue.is_some() && v.dirty, "界面可见的真实状态");
        assert_ne!(std::fs::read(&path).unwrap(), before);
        // 重试：先还原再保存
        let v = save_project_inner(&st, a.id.clone(), None, None).unwrap();
        assert!(!v.dirty && v.save_issue.is_none());
        assert_eq!(ProjectV1::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap(), c);
    }

    #[test]
    fn cmd_w4_commit_failure_keeps_session_connection_and_retry() {
        let d = tmp("w4");
        let st = state(&d);
        let f = d.join("lib").join("a.mp4");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, body(4)).unwrap();
        let fp = f.to_string_lossy().to_string();
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.media.iter_mut().for_each(|m| m.clip_id = None);
        let pr = probe_for(p.media("a").unwrap(), 300_000);
        let probe = |_: &Path| Ok(pr.clone());
        let pid = p.id.clone();
        st.projects.lock().unwrap().insert(pid.clone(), ProjectSlot::new(EditSession::new(p), None, true));
        let r0 = cmd_view(&st, &pid).revision;
        let idx0 = st.index_dirty.load(std::sync::atomic::Ordering::SeqCst);
        let draft = st.paths.projects.join(".autosave").join(format!("{pid}.vmproj"));
        for _ in 0..2 {
            vm_library::db::FAIL_RELEASE.with(|x| x.set(true));
            let e = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, None, &probe).unwrap_err();
            vm_library::db::FAIL_RELEASE.with(|x| x.set(false));
            assert_eq!(e.code, codes::IO, "{}", e.message);
            let v = cmd_view(&st, &pid);
            assert_eq!(v.revision, r0, "提交失败：会话、撤销栈都不变");
            assert!(!v.can_undo);
            assert!(st.db.lock().unwrap().is_autocommit());
            assert!(clips_dump(&st).is_empty());
            let fresh = vm_library::db::open(&d.join("library.db")).unwrap();
            assert_eq!(fresh.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
            assert_eq!(st.index_dirty.load(std::sync::atomic::Ordering::SeqCst), idx0, "失败不发索引刷新通知");
            assert!(!draft.exists(), "失败不写草稿");
            assert!(v.project.media("a").unwrap().clip_id.is_none(), "时间线引用不变");
        }
        let v = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, None, &probe).unwrap();
        assert_eq!(v.revision, r0 + 1, "合法重连恰好增加一次 revision");
        assert_eq!(clips_dump(&st).len(), 1);
        assert!(v.can_undo && draft.exists());
        assert_eq!(st.index_dirty.load(std::sync::atomic::Ordering::SeqCst), idx0 + 1);
    }

    #[test]
    fn cmd_w5_mismatch_and_stale_share_one_token_flow() {
        let d = tmp("w5");
        let f = d.join("lib").join("a.mp4");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let fp = f.to_string_lossy().to_string();
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.media.iter_mut().for_each(|m| m.clip_id = None);
        let mut pr = probe_for(p.media("a").unwrap(), 300_000);
        pr.video.width += 16; // 规格不符
        let probe = |_: &Path| Ok(pr.clone());
        let pid = p.id.clone();
        let mk = |st: &AppState| {
            st.projects.lock().unwrap().insert(pid.clone(), ProjectSlot::new(EditSession::new(p.clone()), None, true));
        };
        std::fs::write(&f, body(2)).unwrap();
        let st = state(&d);
        mk(&st);
        let r0 = cmd_view(&st, &pid).revision;
        let call = |st: &AppState, force: bool, tok: Option<String>| {
            reconnect_media_inner(st, pid.clone(), r0, "a".into(), fp.clone(), force, tok, &probe)
        };
        // 单凭 force 不能跨过确认
        let e = call(&st, true, None).unwrap_err();
        assert_eq!(e.code, "RECONNECT_MISMATCH");
        let tok = e.details["confirm_token"].as_str().unwrap().to_string();
        // 重启：内存凭据失效 → 重新询问，无副作用
        let st2 = state(&d);
        mk(&st2);
        let e = call(&st2, true, Some(tok.clone())).unwrap_err();
        assert_eq!(e.code, "RECONNECT_MISMATCH");
        assert!(clips_dump(&st2).is_empty() && cmd_view(&st2, &pid).revision == r0);
        // 确认期间调换成另一个未入库文件 C：凭据不适用 → 重新询问
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, body(3)).unwrap();
        let e = call(&st, true, Some(tok)).unwrap_err();
        assert_eq!(e.code, "RECONNECT_MISMATCH");
        assert!(clips_dump(&st).is_empty() && cmd_view(&st, &pid).revision == r0);
        // 同一凭据只能用一次；就 C 合法确认一次 → 成功
        let tok_c = e.details["confirm_token"].as_str().unwrap().to_string();
        let v = call(&st, false, Some(tok_c.clone())).unwrap();
        assert_eq!(v.revision, r0 + 1);
        assert_eq!(clips_dump(&st).len(), 1);
        let n = clips_dump(&st).len();
        let _ = reconnect_media_inner(&st, pid.clone(), v.revision, "a".into(), fp.clone(), true, Some(tok_c), &probe);
        assert_eq!(clips_dump(&st).len(), n, "重放不新增");
        // 采样区以外的就地改写（同大小、同修改时间）：凭据作废
        let d3 = tmp("w5-sample");
        let st3 = state(&d3);
        let f3 = d3.join("a.mp4");
        std::fs::write(&f3, body(5)).unwrap();
        st3.projects.lock().unwrap().insert(pid.clone(), ProjectSlot::new(EditSession::new(p.clone()), None, true));
        let fp3 = f3.to_string_lossy().to_string();
        let e = reconnect_media_inner(&st3, pid.clone(), r0, "a".into(), fp3.clone(), false, None, &probe).unwrap_err();
        let tok3 = e.details["confirm_token"].as_str().unwrap().to_string();
        {
            use std::io::{Seek, SeekFrom, Write};
            let t = std::fs::metadata(&f3).unwrap().modified().unwrap();
            let mut fh = std::fs::OpenOptions::new().write(true).open(&f3).unwrap();
            fh.seek(SeekFrom::Start(215_000)).unwrap();
            fh.write_all(&[0x5a; 512]).unwrap();
            fh.set_modified(t).unwrap();
        }
        let e = reconnect_media_inner(&st3, pid.clone(), r0, "a".into(), fp3, false, Some(tok3), &probe).unwrap_err();
        assert_eq!(e.code, "RECONNECT_MISMATCH");
        assert!(clips_dump(&st3).is_empty());
    }

    /// 第七轮 W5 补测：确认凭据 10 分钟过期。过期凭据不能当作确认（重新询问、无副作用、发新凭据）；
    /// 边界对照：新凭据在 9 分 59 秒时仍有效，确认一次即成功。
    #[test]
    fn cmd_w5_confirm_token_expires_after_10_minutes() {
        let d = tmp("w5-ttl");
        let f = d.join("lib").join("a.mp4");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let fp = f.to_string_lossy().to_string();
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        p.media.iter_mut().for_each(|m| m.clip_id = None);
        let mut pr = probe_for(p.media("a").unwrap(), 300_000);
        pr.video.width += 16; // 规格不符：必须确认
        let probe = |_: &Path| Ok(pr.clone());
        let pid = p.id.clone();
        std::fs::write(&f, body(2)).unwrap();
        let st = state(&d);
        st.projects.lock().unwrap().insert(pid.clone(), ProjectSlot::new(EditSession::new(p.clone()), None, true));
        let r0 = cmd_view(&st, &pid).revision;
        let call = |tok: Option<String>| reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, tok, &probe);
        let skew = |s: u64| CLOCK_SKEW.with(|c| c.set(std::time::Duration::from_secs(s)));
        skew(0);
        let e = call(None).unwrap_err();
        assert_eq!(e.code, "RECONNECT_MISMATCH");
        let tok = e.details["confirm_token"].as_str().unwrap().to_string();
        assert_eq!(st.confirms.lock().unwrap().len(), 1);
        // 10 分 1 秒后：凭据过期 → 重新询问（新凭据），不改工程、不写素材库
        skew(601);
        let e = call(Some(tok.clone())).unwrap_err();
        assert_eq!(e.code, "RECONNECT_MISMATCH", "{e:?}");
        let tok2 = e.details["confirm_token"].as_str().unwrap().to_string();
        assert_ne!(tok2, tok);
        assert!(clips_dump(&st).is_empty() && cmd_view(&st, &pid).revision == r0);
        assert!(!st.confirms.lock().unwrap().contains_key(&tok), "过期凭据取出即作废");
        // 过期凭据重放：仍不生效
        let e = call(Some(tok)).unwrap_err();
        assert_eq!(e.code, "RECONNECT_MISMATCH");
        assert!(clips_dump(&st).is_empty() && cmd_view(&st, &pid).revision == r0);
        let tok3 = e.details["confirm_token"].as_str().unwrap().to_string();
        // 边界对照：新凭据（在 601 秒拨钟下签发）再过 599 秒仍有效 → 确认成功
        skew(601 + 599);
        let v = call(Some(tok3)).unwrap();
        skew(0);
        assert_eq!(v.revision, r0 + 1);
        assert_eq!(clips_dump(&st).len(), 1);
        let _ = tok2;
    }

    /// 用随包（或 PATH 上的）ffmpeg 生成纯色亮度为 `y` 的可解码 H.264（rawvideo 管道输入，不依赖 lavfi）
    pub(super) fn gen_marked_video(tools: &vm_media::MediaTools, out: &Path, y: u8) {
        use std::io::Write;
        let (w, h, n) = (320usize, 240usize, 60usize);
        let mut child = std::process::Command::new(&tools.ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "yuv420p",
                "-s",
                "320x240",
                "-r",
                "60",
                "-i",
                "pipe:0",
            ])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "1"])
            .arg(out)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("启动 ffmpeg");
        let mut frame = vec![y; w * h];
        frame.extend(std::iter::repeat_n(128u8, w * h / 2));
        let mut si = child.stdin.take().unwrap();
        for _ in 0..n {
            si.write_all(&frame).unwrap();
        }
        drop(si);
        assert!(child.wait().unwrap().success(), "生成合成视频失败");
    }

    /// 解码成片第 `idx` 帧并缩成 1×1 灰度，返回亮度
    pub(super) fn luma_at(tools: &vm_media::MediaTools, f: &Path, idx: u32) -> u8 {
        let o = std::process::Command::new(&tools.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(f)
            .args(["-vf", &format!("select=eq(n\\,{idx}),scale=1:1,format=gray"), "-frames:v", "1", "-f", "rawvideo", "pipe:1"])
            .output()
            .unwrap();
        assert!(o.status.success() && !o.stdout.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
        o.stdout[0]
    }

    #[test]
    fn cmd_w5_two_decodable_videos_probe_reconnect_undo_save_export() {
        // 两份规格相同、帧标（亮度）不同的可解码视频：A=200、B=50。同路径从 A 换成 B，经命令层真实探测 → 确认 → 重连，
        // 撤销重做、保存重开后导出，解码成片核对画面来自 B。需要 ffmpeg（CI 设 VM_FFMPEG_DIR，沙箱设 VM_ALLOW_PATH_FFMPEG=1）。
        let tools = vm_media::MediaTools::locate()
            .expect("此用例需要 ffmpeg/ffprobe：设置 VM_FFMPEG_DIR 或 VM_ALLOW_PATH_FFMPEG=1（缺失即失败，不跳过）");
        let d = tmp("w5-video");
        let lib = d.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        let fa = lib.join("a.mp4");
        let fb = d.join("b-src.mp4");
        gen_marked_video(&tools, &fa, 200);
        gen_marked_video(&tools, &fb, 50);
        let pa = vm_media::probe(&tools, &fa).unwrap();
        let pb = vm_media::probe(&tools, &fb).unwrap();
        assert_eq!(
            (pa.video.width, pa.video.height, pa.video.time_base, pa.video.duration_pts),
            (pb.video.width, pb.video.height, pb.video.time_base, pb.video.duration_pts),
            "规格相同"
        );
        let st = state(&d);
        let fp = fa.to_string_lossy().to_string();
        let ta = vm_library::reconnect::resolve_target(&st.db.lock().unwrap(), &fp, None).unwrap();
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        let mut ma = pa.to_media_ref("a", &fp);
        ma.clip_id = Some(ta.clip_id.clone());
        ma.media_version = Some(ta.media_version);
        ma.ident = ta.ident.clone();
        p.media = vec![ma.clone()];
        p.timeline.retain(|s| s.media_id == "a");
        p.timeline.truncate(1);
        p.timeline[0].in_pts = ma.start_pts;
        p.timeline[0].out_pts = ma.start_pts + ma.duration_pts;
        let pid = p.id.clone();
        st.projects.lock().unwrap().insert(pid.clone(), ProjectSlot::new(EditSession::new(p), None, true));
        // 同路径换成 B（新文件号）
        std::fs::remove_file(&fa).unwrap();
        std::fs::copy(&fb, &fa).unwrap();
        let probe = |x: &Path| vm_media::probe(&tools, x).map_err(|e| AppError::new(e.code(), e.to_string()));
        let r0 = cmd_view(&st, &pid).revision;
        let e = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, None, &probe).unwrap_err();
        assert_eq!(e.code, "RECONNECT_STALE", "{}", e.message);
        let tok = e.details["confirm_token"].as_str().unwrap().to_string();
        let v = reconnect_media_inner(&st, pid.clone(), r0, "a".into(), fp.clone(), false, Some(tok), &probe).unwrap();
        let nb = v.project.media("a").unwrap().clip_id.clone().unwrap();
        assert_ne!(nb, ta.clip_id);
        // 撤销 → 回到 A 的引用；重做 → B
        {
            let mut g = st.projects.lock().unwrap();
            let s = g.get_mut(&pid).unwrap();
            let r = s.session.revision();
            s.session.undo(r).unwrap();
            assert_eq!(s.session.project().media("a").unwrap().clip_id.as_deref(), Some(ta.clip_id.as_str()));
            let r = s.session.revision();
            s.session.redo(r).unwrap();
            assert_eq!(s.session.project().media("a").unwrap().clip_id.as_deref(), Some(nb.as_str()));
        }
        // 保存、重开
        let saved = save_project_inner(&st, pid.clone(), Some(d.join("w5.vmproj").to_string_lossy().to_string()), None).unwrap();
        let st2 = state(&d);
        let re = open_project_inner(&st2, saved.path.unwrap()).unwrap();
        assert_eq!(re.project.media("a").unwrap().clip_id.as_deref(), Some(nb.as_str()));
        // 导出：计划里的来源身份一致，成片画面来自 B（亮度≈50，不是 A 的 200）
        let plan = vm_core::RenderPlan::compile(&re.project).unwrap();
        let (guards, unverified) = vm_library::identity::trusted_guards(&re.project, &st2.db.lock().unwrap());
        assert!(unverified.is_empty());
        vm_library::identity::check_all(&guards).unwrap();
        let out_dir = d.join("out");
        let o = vm_media::run_export(
            &tools,
            &vm_media::ExportRequest {
                plan: &plan,
                encoder: vm_media::Encoder::X264,
                out_dir: &out_dir,
                base_name: "w5",
                job_id: "w5job",
                free_space_override: None,
                guard: None,
            },
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            |_, _| {},
        )
        .unwrap();
        let (first, mid) = (luma_at(&tools, &o.output, 0), luma_at(&tools, &o.output, 30));
        // 同一套解码测量的两份原片亮度（各自经过同样的色彩范围换算）作参照
        let lb = luma_at(&tools, &fb, 0);
        let a_ref = d.join("a-ref.mp4");
        gen_marked_video(&tools, &a_ref, 200);
        let la = luma_at(&tools, &a_ref, 0);
        eprintln!("成片 {}：第 0 帧亮度 {first}，第 30 帧亮度 {mid}；原片 A={la}、B={lb}", o.output.display());
        for v in [first, mid] {
            assert!(v.abs_diff(lb) + 20 < v.abs_diff(la) && v.abs_diff(lb) <= 25, "成片应来自 B：{first}/{mid}，A={la}，B={lb}");
        }
    }
}
