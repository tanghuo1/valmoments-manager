//! v0.26 迁移：只读解析旧配置（白名单字段）与旧版已解析清单，预检 → 确认 → 事务合并。
//! 同一清单重复导入不增行，不覆盖导入后的新手工修正。旧配置文件只读，绝不改写。

use crate::annotate;
use crate::db::now_ms;
use crate::matchsync::{self, SourceRecord};
use crate::paths::{file_identity, path_key};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const LEGACY_SORTS: &[&str] = &["new", "old", "kills", "long", "big"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LegacyConfig {
    pub clip_dirs: Vec<String>,
    pub replay_dirs: Vec<String>,
    pub favs: Vec<String>,
    pub overrides: BTreeMap<String, i64>,
    pub grid: Option<bool>,
    pub sort: Option<String>,
    pub volume: Option<i64>,
    pub autoplay: Option<bool>,
    pub auto_next: Option<bool>,
    pub problems: Vec<String>,
}

pub fn legacy_config_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from)?;
    Some(appdata.join("ValMomentsManager").join("config.json"))
}

/// 只读解析，逐项报告无效字段。文件缺失返回 None（仍可手动建库）。
pub fn read_config(path: &Path) -> Option<LegacyConfig> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut c = LegacyConfig::default();
    let v: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            c.problems.push(format!("配置文件损坏：{e}"));
            return Some(c);
        }
    };
    let strs = |k: &str, c: &mut LegacyConfig| -> Vec<String> {
        match &v[k] {
            Value::Array(a) => a
                .iter()
                .filter_map(|x| match x.as_str() {
                    Some(s) => Some(s.to_string()),
                    None => {
                        c.problems.push(format!("{k} 中有非字符串项"));
                        None
                    }
                })
                .collect(),
            Value::Null => vec![],
            _ => {
                c.problems.push(format!("{k} 不是列表"));
                vec![]
            }
        }
    };
    c.clip_dirs = strs("clip_dirs", &mut c);
    c.replay_dirs = strs("replay_dirs", &mut c);
    c.favs = strs("favs", &mut c);
    match &v["overrides"] {
        Value::Object(o) => {
            for (k, x) in o {
                match x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok())) {
                    Some(n) if (0..=5).contains(&n) => {
                        c.overrides.insert(k.clone(), n);
                    }
                    _ => c.problems.push(format!("overrides 中 {} 的值无效", crate::paths::file_name(k))),
                }
            }
        }
        Value::Null => {}
        _ => c.problems.push("overrides 不是对象".into()),
    }
    c.grid = v["grid"].as_bool();
    c.sort = match v["sort"].as_str() {
        Some(s) if LEGACY_SORTS.contains(&s) => Some(s.into()),
        Some(s) => {
            c.problems.push(format!("sort 值 {s} 无效"));
            None
        }
        None => None,
    };
    c.volume = v["volume"].as_i64().filter(|x| (0..=100).contains(x));
    c.autoplay = v["autoplay"].as_bool();
    c.auto_next = v["auto_next"].as_bool();
    Some(c)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PreviewItem {
    /// 清单中的原始行号（从 1 起）；旧配置项为 None。预检与提交共用，禁止按位置重新配对。
    #[serde(default)]
    pub row: Option<usize>,
    pub old_key: String,
    pub path: String,
    pub action: String, // new / reuse / conflict / missing
    pub clip_id: Option<String>,
    pub favorite: bool,
    pub kills_override: Option<i64>,
    pub reason: Option<String>,
    /// 预检时的文件身份（新增/复用项）。提交时重算，任一不同 → 本批作废（防止预检后同路径换片）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ident: Option<vm_core::SourceIdent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ImportPreview {
    pub id: String,
    pub manifest_hash: String,
    pub items: Vec<PreviewItem>,
    pub new: usize,
    pub reuse: usize,
    pub conflict: usize,
    pub missing: usize,
    /// 缺字段或清单内重复，不会写入
    #[serde(default)]
    pub invalid: usize,
    pub problems: Vec<String>,
    pub dirs: Vec<String>,
    pub prefs: BTreeMap<String, String>,
}

/// 旧路径 → 现有素材：先文件身份，再原路径，再规范化路径。多候选 → 冲突。
fn locate(c: &Connection, old: &str) -> rusqlite::Result<(String, Option<String>, Option<String>)> {
    if let Some((v, f)) = file_identity(Path::new(old)) {
        let mut st = c.prepare("SELECT id FROM clips WHERE volume_id=?1 AND file_id=?2")?;
        let ids: Vec<String> = st.query_map(params![v, f], |r| r.get(0))?.filter_map(|x| x.ok()).collect();
        if ids.len() == 1 {
            return Ok(("reuse".into(), Some(ids[0].clone()), None));
        }
        if ids.len() > 1 {
            return Ok(("conflict".into(), None, Some("同一文件对应多条素材".into())));
        }
    }
    if let Some(id) = c.query_row("SELECT id FROM clips WHERE path=?1", params![old], |r| r.get::<_, String>(0)).optional()? {
        return Ok(("reuse".into(), Some(id), None));
    }
    if let Some(id) = c.query_row("SELECT id FROM clips WHERE path_key=?1", params![path_key(old)], |r| r.get::<_, String>(0)).optional()? {
        return Ok(("reuse".into(), Some(id), None));
    }
    if Path::new(old).is_file() {
        return Ok(("new".into(), None, None));
    }
    Ok(("missing".into(), None, Some("文件不存在（可能已移动或外接盘未连接）".into())))
}

fn ident_for(action: &str, path: &str) -> Option<vm_core::SourceIdent> {
    if action == "new" || action == "reuse" {
        crate::identity::capture(Path::new(path))
    } else {
        None
    }
}

fn hash_str(s: &str) -> String {
    format!("{:016x}", crate::scan::fxhash(s))
}

/// 预检旧配置：收藏与人工几杀逐条定位。
pub fn preview_config(c: &Connection, cfg: &LegacyConfig) -> rusqlite::Result<ImportPreview> {
    let mut p = ImportPreview { problems: cfg.problems.clone(), ..Default::default() };
    let mut keys: BTreeMap<String, (String, bool, Option<i64>)> = BTreeMap::new();
    for f in &cfg.favs {
        keys.entry(path_key(f)).or_insert((f.clone(), false, None)).1 = true;
    }
    for (k, v) in &cfg.overrides {
        let e = keys.entry(path_key(k)).or_insert((k.clone(), false, None));
        e.2 = Some(*v);
    }
    for (key, (path, fav, ov)) in keys {
        let (action, clip, reason) = locate(c, &path)?;
        let ident = ident_for(&action, &path);
        p.items.push(PreviewItem {
            row: None,
            old_key: key,
            path,
            action,
            clip_id: clip,
            favorite: fav,
            kills_override: ov,
            reason,
            ident,
        });
    }
    let mut dirs: Vec<String> = cfg.clip_dirs.clone();
    for d in crate::aclos::default_clip_dirs() {
        let s = d.to_string_lossy().to_string();
        if !dirs.iter().any(|x| path_key(x) == path_key(&s)) {
            dirs.push(s);
        }
    }
    p.dirs = dirs;
    if let Some(s) = &cfg.sort {
        p.prefs.insert("sort".into(), s.clone());
    }
    for (k, v) in [("grid", cfg.grid), ("autoplay", cfg.autoplay), ("auto_next", cfg.auto_next)] {
        if let Some(b) = v {
            p.prefs.insert(k.into(), b.to_string());
        }
    }
    if let Some(v) = cfg.volume {
        p.prefs.insert("volume".into(), v.to_string());
    }
    p.manifest_hash = hash_str(&serde_json::to_string(cfg).unwrap());
    p.id = format!("cfg-{}", p.manifest_hash);
    count(&mut p);
    Ok(p)
}

fn count(p: &mut ImportPreview) {
    p.new = p.items.iter().filter(|i| i.action == "new").count();
    p.reuse = p.items.iter().filter(|i| i.action == "reuse").count();
    p.conflict = p.items.iter().filter(|i| i.action == "conflict").count();
    p.missing = p.items.iter().filter(|i| i.action == "missing").count();
    p.invalid = p.items.iter().filter(|i| i.action == "invalid" || i.action == "duplicate").count();
}

/// 执行配置导入（一次事务）。确认时重新预检，若与预检结果不同返回 Err("STALE")。
pub fn commit_config(c: &Connection, cfg: &LegacyConfig, expected: &ImportPreview) -> Result<ImportPreview, String> {
    let fresh = preview_config(c, cfg).map_err(|e| e.to_string())?;
    if fresh.manifest_hash != expected.manifest_hash || fresh.items != expected.items {
        return Err("STALE：素材或配置在预检后发生变化，请重新预检".into());
    }
    let tx = c.unchecked_transaction().map_err(|e| e.to_string())?;
    for d in &fresh.dirs {
        crate::scan::add_source(&tx, d, "clip_dir", "legacy").map_err(|e| e.to_string())?;
    }
    for d in &cfg.replay_dirs {
        crate::scan::add_source(&tx, d, "replay_dir", "legacy").map_err(|e| e.to_string())?;
    }
    let started = tx
        .query_row("SELECT started_ms FROM import_runs WHERE id=?1", params![fresh.id], |r| r.get::<_, i64>(0))
        .optional()
        .map_err(|e| e.to_string())?;
    for it in &fresh.items {
        let clip = match (&it.action[..], &it.clip_id) {
            ("reuse", Some(id)) => Some(id.clone()),
            ("new", _) => {
                let m = std::fs::metadata(&it.path).map_err(|e| e.to_string())?;
                let mt =
                    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                Some(matchsync::register_file(&tx, &it.path, None, m.len() as i64, mt).map_err(|e| e.to_string())?)
            }
            _ => None,
        };
        if let Some(id) = &clip {
            apply_manual(&tx, id, it.favorite.then_some(true), it.kills_override, started)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO legacy_map(run_id, old_key, clip_id, status) VALUES(?1,?2,?3,?4)",
            params![fresh.id, it.old_key, clip, it.action],
        )
        .map_err(|e| e.to_string())?;
    }
    for (k, v) in &fresh.prefs {
        crate::db::set_pref(&tx, &format!("legacy.{k}"), v).map_err(|e| e.to_string())?;
    }
    tx.execute(
        "INSERT INTO import_runs(id, kind, started_ms, finished_ms, manifest_hash, stats_json) VALUES(?1,'config',?2,?2,?3,?4)
         ON CONFLICT(id) DO UPDATE SET finished_ms=excluded.finished_ms, stats_json=excluded.stats_json",
        params![
            fresh.id,
            now_ms(),
            fresh.manifest_hash,
            serde_json::json!({"new": fresh.new, "reuse": fresh.reuse, "conflict": fresh.conflict, "missing": fresh.missing}).to_string()
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(fresh)
}

/// 写入人工值：只补空，不覆盖。新库里已有的手工几杀（含 0）和收藏永远优先；收藏只会被加上、不会被取消。
fn apply_manual(c: &Connection, clip: &str, fav: Option<bool>, ov: Option<i64>, _last_import: Option<i64>) -> Result<(), String> {
    let cur = annotate::get(c, clip).map_err(|e| e.to_string())?;
    let ch = annotate::AnnotationChange {
        favorite: fav.filter(|f| *f && !cur.favorite),
        kills_override: ov.filter(|_| cur.kills_override.is_none()).map(Some),
        ..Default::default()
    };
    if ch.favorite.is_some() || ch.kills_override.is_some() {
        annotate::set(c, clip, &ch).map_err(|e| e.to_string())?;
        // 导入写入的时间记为导入时刻，之后的手工修改才算新修正
    }
    Ok(())
}

// ---------------------------------------------------------------- 旧版已解析清单

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub version: u32,
    #[serde(default)]
    pub synthetic: bool,
    pub account_id: Option<String>,
    pub account_alias: Option<String>,
    pub clips: Vec<Value>,
}

pub fn preview_manifest(c: &Connection, manifest_path: &Path) -> Result<(Manifest, ImportPreview), String> {
    let text = std::fs::read_to_string(manifest_path).map_err(|e| format!("无法读取清单：{e}"))?;
    let m: Manifest = serde_json::from_str(&text).map_err(|e| format!("清单格式错误：{e}"))?;
    let base = manifest_path.parent().unwrap_or(Path::new("."));
    let mut p = ImportPreview { manifest_hash: hash_str(&text), ..Default::default() };
    p.id = format!("man-{}", p.manifest_hash);
    if m.account_id.is_none() {
        p.problems.push("清单没有 account_id：对局归属保持未知，不会合并".into());
    }
    let mut seen_paths: BTreeMap<String, usize> = BTreeMap::new();
    let mut seen_keys: BTreeMap<String, usize> = BTreeMap::new();
    for (i, cl) in m.clips.iter().enumerate() {
        let row = i + 1;
        let fav = cl["is_favorite"].as_bool().unwrap_or(false);
        let ov = cl["kills_override"].as_i64().filter(|k| (0..=5).contains(k));
        // 每条都留在预检名单里（带原行号），无效行也显示原因，绝不静默跳过后再按位置配对
        let Some(rel) = cl["path"].as_str().filter(|s| !s.trim().is_empty()) else {
            p.problems.push(format!("第 {row} 条缺少 path，已跳过"));
            p.items.push(PreviewItem {
                row: Some(row),
                old_key: format!("row:{row}"),
                path: String::new(),
                action: "invalid".into(),
                clip_id: None,
                favorite: fav,
                kills_override: ov,
                reason: Some("缺少 path".into()),
                ident: None,
            });
            continue;
        };
        let abs = resolve_rel(base, rel);
        let key = cl["record_id"].as_str().filter(|s| !s.trim().is_empty()).map(String::from).unwrap_or_else(|| path_key(&abs));
        let dup = seen_paths.get(&path_key(&abs)).or_else(|| seen_keys.get(&key)).copied();
        if let Some(first) = dup {
            p.items.push(PreviewItem {
                row: Some(row),
                old_key: format!("row:{row}"),
                path: abs,
                action: "duplicate".into(),
                clip_id: None,
                favorite: fav,
                kills_override: ov,
                reason: Some(format!("与第 {first} 条重复，已跳过")),
                ident: None,
            });
            continue;
        }
        seen_paths.insert(path_key(&abs), row);
        seen_keys.insert(key.clone(), row);
        let (action, clip, reason) = locate(c, &abs).map_err(|e| e.to_string())?;
        let ident = ident_for(&action, &abs);
        p.items.push(PreviewItem {
            row: Some(row),
            old_key: key,
            path: abs,
            action,
            clip_id: clip,
            favorite: fav,
            kills_override: ov,
            reason,
            ident,
        });
    }
    count(&mut p);
    Ok((m, p))
}

fn resolve_rel(base: &Path, rel: &str) -> String {
    let p = Path::new(rel);
    let is_abs = p.is_absolute() || rel.len() > 2 && rel.as_bytes()[1] == b':' || rel.starts_with("\\\\");
    if is_abs {
        rel.to_string()
    } else {
        base.join(rel.replace('\\', "/")).to_string_lossy().to_string()
    }
}

pub fn commit_manifest(c: &Connection, manifest_path: &Path, expected: &ImportPreview) -> Result<ImportPreview, String> {
    commit_manifest_with(c, manifest_path, expected, None)
}

/// 清单写入（素材、人工值、标签、锚点）与对局关联在同一事务里提交；`before_commit` 返回 Err 时整体回滚（测试中断用）。
pub fn commit_manifest_with(
    c: &Connection,
    manifest_path: &Path,
    expected: &ImportPreview,
    before_commit: Option<&dyn Fn() -> Result<(), String>>,
) -> Result<ImportPreview, String> {
    let (m, fresh) = preview_manifest(c, manifest_path)?;
    if fresh.manifest_hash != expected.manifest_hash || fresh.items != expected.items {
        return Err("STALE：清单或素材在预检后发生变化，请重新预检".into());
    }
    let started: Option<i64> = c
        .query_row("SELECT started_ms FROM import_runs WHERE id=?1", params![fresh.id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    let tx = c.unchecked_transaction().map_err(|e| e.to_string())?;
    let source = if m.synthetic { "legacy-manifest-synthetic" } else { "legacy-manifest" };
    let mut records = Vec::new();
    for it in &fresh.items {
        // 按预检时记录的原行号取原始数据
        let Some(cl) = it.row.and_then(|r| m.clips.get(r - 1)) else {
            return Err(format!("预检行号无效：{:?}", it.row));
        };
        if it.action == "invalid" || it.action == "duplicate" {
            continue;
        }
        let clip = match (&it.action[..], &it.clip_id) {
            ("reuse", Some(id)) => Some(id.clone()),
            ("new", _) => {
                let md = std::fs::metadata(&it.path).map_err(|e| e.to_string())?;
                let mt = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                Some(matchsync::register_file(&tx, &it.path, None, md.len() as i64, mt).map_err(|e| e.to_string())?)
            }
            _ => None,
        };
        if let Some(id) = &clip {
            apply_manual(&tx, id, it.favorite.then_some(true), it.kills_override, started)?;
            for t in cl["tags"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
                annotate::add_tag(&tx, id, t).map_err(|e| e.to_string())?;
            }
            if let (Some(a), None) = (cl["anchor_sec"].as_f64(), annotate::get(&tx, id).map_err(|e| e.to_string())?.anchor_ms) {
                tx.execute(
                    "UPDATE annotations SET anchor_ms=?2, anchor_source=?3 WHERE clip_id=?1",
                    params![id, (a * 1000.0).round() as i64, cl["anchor_source"].as_str().unwrap_or("legacy")],
                )
                .map_err(|e| e.to_string())?;
                if tx.changes() == 0 {
                    tx.execute(
                        "INSERT INTO annotations(clip_id, favorite, anchor_ms, anchor_source, updated_ms) VALUES(?1,0,?2,?3,?4)",
                        params![id, (a * 1000.0).round() as i64, cl["anchor_source"].as_str().unwrap_or("legacy"), now_ms()],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }
        if it.action != "missing" && it.action != "conflict" {
            records.push(SourceRecord {
                record_id: it.old_key.clone(),
                revision: cl["revision"].as_i64().unwrap_or(1),
                account_id: cl["account_id"].as_str().map(String::from).or_else(|| m.account_id.clone()),
                match_id: cl["match_id"].as_str().map(String::from),
                video_path: Some(it.path.clone()),
                time_ms: cl["time_ms"].as_i64().filter(|t| *t > 0),
                source: source.into(),
                agent: cl["agent"].as_str().map(String::from),
                map: cl["map"].as_str().map(String::from),
                mode: cl["mode"].as_str().map(String::from),
                score: cl["score"].as_str().map(String::from),
                kda: cl["kda"].as_str().map(String::from),
                won: cl["won"].as_bool(),
                kills: cl["kills"].as_u64().filter(|k| *k <= 5).map(|k| k as u8),
                type_name: cl["type_name"].as_str().map(String::from),
                is_upload: None,
            });
        }
        tx.execute(
            "INSERT OR REPLACE INTO legacy_map(run_id, old_key, clip_id, status) VALUES(?1,?2,?3,?4)",
            params![fresh.id, it.old_key, clip, it.action],
        )
        .map_err(|e| e.to_string())?;
    }
    if let (Some(acc), Some(alias)) = (&m.account_id, &m.account_alias) {
        tx.execute("INSERT OR IGNORE INTO accounts(id, alias, origin) VALUES(?1,?2,'legacy')", params![acc, alias])
            .map_err(|e| e.to_string())?;
    }
    tx.execute(
        "INSERT INTO import_runs(id, kind, started_ms, finished_ms, manifest_hash, stats_json) VALUES(?1,'manifest',?2,?2,?3,?4)
         ON CONFLICT(id) DO UPDATE SET finished_ms=excluded.finished_ms",
        params![
            fresh.id,
            now_ms(),
            fresh.manifest_hash,
            serde_json::json!({"new": fresh.new, "reuse": fresh.reuse, "missing": fresh.missing, "invalid": fresh.invalid}).to_string()
        ],
    )
    .map_err(|e| e.to_string())?;
    // 对局关联与清单写入同一事务：任一步失败整体回滚，不会留下半导入
    matchsync::ingest_tx(&tx, source, &fresh.manifest_hash, &records)?;
    if let Some(h) = before_commit {
        h()?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAN: &str = include_str!("../../../tests/fixtures/valmoments/legacy-manifest.json");

    #[test]
    fn s5_file_swapped_between_preview_and_commit_is_stale() {
        let d = std::env::temp_dir().join(format!("vmlegacy-s5-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let man_dir = d.join("旧版 导出");
        std::fs::create_dir_all(man_dir.join("media")).unwrap();
        for n in ["a", "b", "c"] {
            std::fs::write(man_dir.join(format!("media/{n}.mp4")), format!("original {n}")).unwrap();
        }
        let mp = man_dir.join("legacy-manifest.json");
        std::fs::write(&mp, MAN).unwrap();
        let c = crate::db::open(&d.join("db.sqlite")).unwrap();
        let q = |s: &str| -> i64 { c.query_row(s, [], |r| r.get(0)).unwrap() };
        // new → new：预检后同路径换成另一个文件（另起文件号）
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        assert_eq!(pv.new, 3);
        let tmp = man_dir.join("media/b.tmp");
        std::fs::write(&tmp, "another file b!").unwrap();
        std::fs::rename(&tmp, man_dir.join("media/b.mp4")).unwrap();
        assert!(commit_manifest(&c, &mp, &pv).unwrap_err().starts_with("STALE"), "换片后本批作废");
        assert_eq!(q("SELECT count(*) FROM clips"), 0, "没有写入任何素材");
        assert_eq!(q("SELECT count(*) FROM annotations"), 0, "不继承收藏或人工值");
        // 重新预检后正常提交；同一份预检重复提交被拒
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        commit_manifest(&c, &mp, &pv).unwrap();
        assert!(commit_manifest(&c, &mp, &pv).unwrap_err().starts_with("STALE"), "重复提交旧预检");
        // reuse → 内容变更（同文件号改写）
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        assert_eq!(pv.reuse, 3);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(man_dir.join("media/a.mp4"), "rewritten a with new content").unwrap();
        let fav_before = q("SELECT count(*) FROM annotations WHERE favorite=1");
        assert!(commit_manifest(&c, &mp, &pv).unwrap_err().starts_with("STALE"));
        assert_eq!(q("SELECT count(*) FROM annotations WHERE favorite=1"), fav_before);
        // 失联 → 重连：预检时缺失，提交前文件回来
        std::fs::rename(man_dir.join("media/c.mp4"), d.join("c.away")).unwrap();
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        std::fs::rename(d.join("c.away"), man_dir.join("media/c.mp4")).unwrap();
        assert!(commit_manifest(&c, &mp, &pv).unwrap_err().starts_with("STALE"));
        // 稳定对照：不动文件，幂等
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        commit_manifest(&c, &mp, &pv).unwrap();
        assert_eq!(q("SELECT count(*) FROM clips"), 3);
        assert_eq!(q("SELECT count(*) FROM annotations WHERE favorite=1"), 1);
        assert_eq!(q("SELECT count(*) FROM annotations WHERE kills_override IS NOT NULL"), 1);
    }

    #[test]
    fn data01_manifest_twice_and_config() {
        let d = std::env::temp_dir().join(format!("vmlegacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let man_dir = d.join("旧版 导出");
        for n in ["a", "b", "c"] {
            std::fs::create_dir_all(man_dir.join("media")).unwrap();
            std::fs::write(man_dir.join(format!("media/{n}.mp4")), n).unwrap();
        }
        let mp = man_dir.join("legacy-manifest.json");
        std::fs::write(&mp, MAN).unwrap();
        let c = crate::db::open(&d.join("db.sqlite")).unwrap();
        for round in 0..2 {
            let (_, pv) = preview_manifest(&c, &mp).unwrap();
            if round == 0 {
                assert_eq!((pv.new, pv.reuse), (3, 0));
            } else {
                assert_eq!((pv.new, pv.reuse), (0, 3));
            }
            commit_manifest(&c, &mp, &pv).unwrap();
            let q = |s: &str| -> i64 { c.query_row(s, [], |r| r.get(0)).unwrap() };
            assert_eq!(q("SELECT count(*) FROM clips"), 3);
            assert_eq!(q("SELECT count(*) FROM annotations WHERE favorite=1"), 1);
            assert_eq!(q("SELECT count(*) FROM annotations WHERE kills_override IS NOT NULL"), 1);
            assert_eq!(q("SELECT count(*) FROM clip_matches"), 3);
            assert_eq!(q("SELECT count(*) FROM matches WHERE won IS NULL"), 0);
        }
        // 导入后手工把 b 的覆盖改成 0，再导入不覆盖
        let b: String = c.query_row("SELECT id FROM clips WHERE file_name='b.mp4'", [], |r| r.get(0)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        annotate::set(&c, &b, &annotate::AnnotationChange { kills_override: Some(Some(0)), ..Default::default() }).unwrap();
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        commit_manifest(&c, &mp, &pv).unwrap();
        assert_eq!(annotate::get(&c, &b).unwrap().kills_override, Some(0));
        // 预检后素材变化 → STALE
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        std::fs::remove_file(man_dir.join("media/c.mp4")).unwrap();
        c.execute("DELETE FROM clips WHERE file_name='c.mp4'", []).unwrap();
        assert!(commit_manifest(&c, &mp, &pv).unwrap_err().starts_with("STALE"));

        // 旧配置：大小写/空格/中文路径、手动值 0、坏字段
        let cfgp = d.join("config.json");
        let a_path = man_dir.join("media/a.mp4").to_string_lossy().to_string();
        let cfg_json = serde_json::json!({
            "clip_dirs": [man_dir.join("media").to_string_lossy()], "replay_dirs": [],
            "favs": [a_path.to_uppercase(), "Z:/外接盘/离线.mp4"],
            "overrides": {path_key(&a_path): 0, "x": "abc"},
            "sort": "kills", "volume": 55, "grid": false, "autoplay": true, "auto_next": false, "mystery": 1
        });
        std::fs::write(&cfgp, cfg_json.to_string()).unwrap();
        let before = std::fs::read(&cfgp).unwrap();
        let cfg = read_config(&cfgp).unwrap();
        assert_eq!(cfg.sort.as_deref(), Some("kills"));
        assert_eq!(cfg.problems.len(), 1, "{:?}", cfg.problems);
        let pv = preview_config(&c, &cfg).unwrap();
        assert_eq!(pv.missing, 1);
        let a: String = c.query_row("SELECT id FROM clips WHERE file_name='a.mp4'", [], |r| r.get(0)).unwrap();
        commit_config(&c, &cfg, &pv).unwrap();
        assert_eq!(annotate::get(&c, &a).unwrap().kills_override, Some(0));
        assert!(annotate::get(&c, &a).unwrap().favorite);
        assert_eq!(std::fs::read(&cfgp).unwrap(), before, "旧配置只读");
        // 损坏配置
        std::fs::write(&cfgp, "{bad").unwrap();
        assert!(!read_config(&cfgp).unwrap().problems.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn setup(tag: &str, names: &[&str]) -> (PathBuf, PathBuf, Connection) {
        let d = std::env::temp_dir().join(format!("vmlegacy-r5-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let man_dir = d.join("清单");
        std::fs::create_dir_all(man_dir.join("media")).unwrap();
        for n in names {
            std::fs::write(man_dir.join(format!("media/{n}.mp4")), n).unwrap();
        }
        let c = crate::db::open(&d.join("db.sqlite")).unwrap();
        (d, man_dir, c)
    }

    fn info(c: &Connection, file: &str) -> (Option<String>, Option<String>, bool, Option<i64>, Vec<String>) {
        let id: String = c.query_row("SELECT id FROM clips WHERE file_name=?1", params![file], |r| r.get(0)).unwrap();
        let (agent, map): (Option<String>, Option<String>) = c
            .query_row(
                "SELECT m.agent, m.map FROM clip_matches cm JOIN matches m ON m.id=cm.match_id WHERE cm.clip_id=?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap()
            .unwrap_or((None, None));
        let a = annotate::get(c, &id).unwrap();
        let mut st =
            c.prepare("SELECT t.name FROM clip_tags ct JOIN tags t ON t.id=ct.tag_id WHERE ct.clip_id=?1 ORDER BY t.name").unwrap();
        let tags: Vec<String> = st.query_map(params![id], |r| r.get(0)).unwrap().filter_map(|x| x.ok()).collect();
        (agent, map, a.favorite, a.kills_override, tags)
    }

    /// R5：第一行缺路径、第二行有效 → 第二行的标签/对局字段只能来自第二行；中间坏行同理。
    #[test]
    fn r5_missing_path_rows_do_not_shift_fields() {
        let (d, man_dir, c) = setup("shift", &["b", "d"]);
        let mp = man_dir.join("m.json");
        let man = serde_json::json!({"version": 1, "account_id": "acc-1", "clips": [
            {"record_id": "r-a", "agent": "错位芮娜", "map": "错位地图", "tags": ["错位标签"], "is_favorite": true, "kills_override": 5, "match_id": "m-a"},
            {"record_id": "r-b", "path": "media/b.mp4", "agent": "捷风", "map": "森寒冬港", "tags": ["正确B"], "match_id": "m-b"},
            {"record_id": "r-c", "path": "", "agent": "错位2", "match_id": "m-c"},
            {"record_id": "r-d", "path": "media/d.mp4", "agent": "霓虹", "map": "日落之城", "tags": ["正确D"], "match_id": "m-d", "kills_override": 0}
        ]});
        std::fs::write(&mp, man.to_string()).unwrap();
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        assert_eq!((pv.new, pv.invalid), (2, 2));
        assert_eq!(pv.items.iter().map(|i| i.row.unwrap()).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        commit_manifest(&c, &mp, &pv).unwrap();
        assert_eq!(info(&c, "b.mp4"), (Some("捷风".into()), Some("森寒冬港".into()), false, None, vec!["正确B".into()]));
        assert_eq!(info(&c, "d.mp4"), (Some("霓虹".into()), Some("日落之城".into()), false, Some(0), vec!["正确D".into()]));
        let n: i64 = c.query_row("SELECT count(*) FROM clips", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// R5：缺账号导入 → 补齐账号后重导能关联；重复导入不增行；手工 0 与收藏不被清单覆盖；清单内重复行跳过。
    #[test]
    fn r5_account_backfill_reimport_and_manual_priority() {
        let (d, man_dir, c) = setup("acct", &["a", "b"]);
        let mp = man_dir.join("m.json");
        let clips = serde_json::json!([
            {"record_id": "r-a", "path": "media/a.mp4", "agent": "芮娜", "match_id": "M-1", "kills_override": 4, "is_favorite": false},
            {"record_id": "r-b", "path": "media/b.mp4", "agent": "芮娜", "match_id": "M-1"},
            {"record_id": "r-b2", "path": "media/b.mp4", "agent": "重复行", "match_id": "M-9"}
        ]);
        std::fs::write(&mp, serde_json::json!({"version": 1, "clips": clips}).to_string()).unwrap();
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        assert_eq!(pv.invalid, 1, "清单内重复行");
        commit_manifest(&c, &mp, &pv).unwrap();
        let q = |s: &str| -> i64 { c.query_row(s, [], |r| r.get(0)).unwrap() };
        assert_eq!(q("SELECT count(*) FROM clip_matches"), 0, "缺账号不合并");
        assert_eq!(q("SELECT count(*) FROM records WHERE status='pending'"), 2);
        // 导入后用户手工把 a 改成 0 并收藏
        let a: String = c.query_row("SELECT id FROM clips WHERE file_name='a.mp4'", [], |r| r.get(0)).unwrap();
        annotate::set(&c, &a, &annotate::AnnotationChange { kills_override: Some(Some(0)), favorite: Some(true), ..Default::default() })
            .unwrap();
        // 补齐账号后重导（同修订号）
        std::fs::write(&mp, serde_json::json!({"version": 1, "account_id": "acc-9", "clips": clips}).to_string()).unwrap();
        for _ in 0..2 {
            let (_, pv) = preview_manifest(&c, &mp).unwrap();
            commit_manifest(&c, &mp, &pv).unwrap();
        }
        assert_eq!(q("SELECT count(*) FROM clips"), 2);
        assert_eq!(q("SELECT count(*) FROM clip_matches"), 2, "补账号后两段都关联");
        assert_eq!(q("SELECT count(*) FROM matches"), 1, "同场两段归同一对局");
        assert_eq!(q("SELECT count(*) FROM records WHERE status='pending'"), 0);
        let ann = annotate::get(&c, &a).unwrap();
        assert_eq!((ann.kills_override, ann.favorite), (Some(0), true), "手工 0 与收藏优先");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// R5：事务中断（对局关联之后、提交之前失败）→ 素材、标签、关联全部回滚，可重试成功。
    #[test]
    fn r5_interrupted_commit_rolls_back_everything() {
        let (d, man_dir, c) = setup("tx", &["a", "b", "c"]);
        let mp = man_dir.join("legacy-manifest.json");
        std::fs::write(&mp, MAN).unwrap();
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        let fail = || -> Result<(), String> { Err("模拟断电".into()) };
        assert!(commit_manifest_with(&c, &mp, &pv, Some(&fail)).is_err());
        let q = |s: &str| -> i64 { c.query_row(s, [], |r| r.get(0)).unwrap() };
        for t in ["clips", "annotations", "clip_tags", "clip_matches", "records", "import_runs", "legacy_map", "source_cursors"] {
            assert_eq!(q(&format!("SELECT count(*) FROM {t}")), 0, "{t} 应为空（无半导入）");
        }
        let (_, pv) = preview_manifest(&c, &mp).unwrap();
        commit_manifest(&c, &mp, &pv).unwrap();
        assert_eq!((q("SELECT count(*) FROM clips"), q("SELECT count(*) FROM clip_matches")), (3, 3));
        let _ = std::fs::remove_dir_all(&d);
    }
}
