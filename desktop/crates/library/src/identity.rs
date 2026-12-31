//! 源文件身份：建立引用时记录，导出各阶段核对。
//!
//! 只比较元数据与一小段内容（64 KiB），不做全文件散列，也不逐帧读文件。
//! 判定：
//! - 文件不在 → Offline
//! - 卷/文件号不同，或内容签名不同 → Replaced（同路径换成了另一个文件，包括原子替换与同文件号整体改写）
//! - 文件号与签名相同但大小或修改时间变了 → Changing（仍在写入或被局部改写），同样拒绝，提示稍后重试或重新连接

use crate::paths;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use vm_core::SourceIdent;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mismatch {
    Offline,
    Replaced(String),
    Changing(String),
}

impl Mismatch {
    pub fn message(&self, name: &str) -> String {
        match self {
            Mismatch::Offline => format!("素材离线：{name}"),
            Mismatch::Replaced(w) => format!("素材已被换成另一个文件（{w}）：{name}，请重新连接核对后再导出"),
            Mismatch::Changing(w) => format!("素材仍在写入或已被修改（{w}）：{name}，请稍后重试或重新连接"),
        }
    }
}

fn mtime(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// 读取磁盘上的当前身份。
pub fn capture(p: &Path) -> Option<SourceIdent> {
    let m = std::fs::metadata(p).ok()?;
    if !m.is_file() {
        return None;
    }
    let (vol, fid) = paths::file_identity(p).map_or((None, None), |(a, b)| (Some(a), Some(b)));
    Some(SourceIdent { size: m.len(), mtime_ms: mtime(&m), volume_id: vol, file_id: fid, content_sig: paths::content_sig(p) })
}

/// 素材库里记录的身份（扫描时写入）。签名为空的旧记录：若磁盘元数据与库一致，用磁盘签名补上。
pub fn from_db(c: &Connection, clip_id: &str) -> Option<SourceIdent> {
    let row: Option<(String, i64, i64, Option<String>, Option<String>, Option<String>)> = c
        .query_row("SELECT path, size, mtime_ms, volume_id, file_id, content_sig FROM clips WHERE id=?1", params![clip_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()
        .ok()
        .flatten();
    let (path, size, mt, vol, fid, sig) = row?;
    let mut id = SourceIdent { size: size as u64, mtime_ms: mt, volume_id: vol, file_id: fid, content_sig: sig };
    if id.content_sig.is_none() {
        if let Some(now) = capture(Path::new(&path)) {
            if check(&id, Path::new(&path)).is_ok() {
                id.content_sig = now.content_sig;
            }
        }
    }
    Some(id)
}

/// 核对磁盘当前文件与期望身份。
pub fn check(expected: &SourceIdent, p: &Path) -> Result<(), Mismatch> {
    let Some(now) = capture(p) else { return Err(Mismatch::Offline) };
    let fid_differs = match (&expected.volume_id, &expected.file_id, &now.volume_id, &now.file_id) {
        (Some(a), Some(b), Some(c), Some(d)) => a != c || b != d,
        _ => false,
    };
    if fid_differs {
        return Err(Mismatch::Replaced("文件号不同".into()));
    }
    if let (Some(a), Some(b)) = (&expected.content_sig, &now.content_sig) {
        if a != b {
            return Err(Mismatch::Replaced("内容不同".into()));
        }
    }
    if now.size != expected.size {
        return Err(Mismatch::Changing(format!("大小 {} → {}", expected.size, now.size)));
    }
    if now.mtime_ms != expected.mtime_ms {
        return Err(Mismatch::Changing("修改时间不同".into()));
    }
    Ok(())
}

/// 一组源文件的核对（导出计划里时间线实际用到的素材）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Guard {
    pub media_id: String,
    pub path: String,
    pub ident: SourceIdent,
}

pub fn check_all(guards: &[Guard]) -> Result<(), (String, Mismatch)> {
    for g in guards {
        check(&g.ident, Path::new(&g.path)).map_err(|e| (g.media_id.clone(), e))?;
    }
    Ok(())
}

/// 时间线实际用到的每份素材的可信来源：工程引用里记录的身份（便携工程），或素材库记录。
/// 两者都没有 → 列入待核对（返回第二项），不拿此刻磁盘上的同名文件当作原件。
pub fn trusted_guards(p: &vm_core::ProjectV1, c: &Connection) -> (Vec<Guard>, Vec<String>) {
    let used = p.used_media_ids();
    let mut ok = Vec::new();
    let mut unverified = Vec::new();
    for m in p.media.iter().filter(|m| used.contains(&m.id)) {
        match m.ident.clone().or_else(|| m.clip_id.as_deref().and_then(|cid| from_db(c, cid))) {
            Some(ident) => ok.push(Guard { media_id: m.id.clone(), path: m.path.clone(), ident }),
            None => unverified.push(m.id.clone()),
        }
    }
    (ok, unverified)
}

/// 导出期间固定来源：Windows 上以「只允许别人读」的共享方式打开，替换、改写、删除都会失败；
/// 其他平台无法强制，只靠前后核对。返回的句柄在导出结束后释放。
pub struct Pin(#[allow(dead_code)] Vec<std::fs::File>);

pub fn pin(guards: &[Guard]) -> Result<Pin, (String, String)> {
    let mut v = Vec::new();
    for g in guards {
        let f = open_shared_read(Path::new(&g.path)).map_err(|e| (g.media_id.clone(), e.to_string()))?;
        v.push(f);
    }
    Ok(Pin(v))
}

#[cfg(windows)]
fn open_shared_read(p: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(p)
}

#[cfg(not(windows))]
fn open_shared_read(p: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(p)
}

/// 第七轮 W5：高风险替换确认时对用户选中的「单个文件」按需计算完整内容摘要（日常浏览仍只用快速指纹）。
/// - 全局闸门：同一时刻最多一个完整摘要在算（限制并发，不拖慢其他读盘）；
/// - 可取消（`cancel` 置位即停，返回 `DigestError::Cancelled`）、可报告进度（已读字节 / 总字节）；
/// - 读之前、读完之后核对文件身份一致，并在读的整个过程中以「只允许别人读」打开（Windows 上改写会失败），
///   核验期间文件被改写 → `DigestError::Changed`；
/// - 只在用户确认换片 / 规格不符时调用，绝不在启动或扫描时遍历全库。
pub struct DigestCtl<'a> {
    pub cancel: Option<&'a std::sync::atomic::AtomicBool>,
    pub progress: Option<&'a (dyn Fn(u64, u64) + Sync)>,
}

impl DigestCtl<'_> {
    pub const NONE: DigestCtl<'static> = DigestCtl { cancel: None, progress: None };
}

#[derive(Debug, Clone, PartialEq)]
pub enum DigestError {
    Cancelled,
    Changed,
    Io(String),
}

impl DigestError {
    pub fn message(&self) -> String {
        match self {
            DigestError::Cancelled => "已取消完整内容核对，未做任何修改".into(),
            DigestError::Changed => "文件在核对完整内容期间发生了变化，未做任何修改，请重试".into(),
            DigestError::Io(e) => format!("读不到这个文件的完整内容（{e}），未做任何修改"),
        }
    }
}

static DIGEST_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// 测试与基准：累计读取的字节数（验证额外读取量 = 一遍文件大小）
pub static DIGEST_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 完整内容摘要（SHA-256 十六进制）与读之前的身份
pub fn full_digest(p: &Path, ctl: &DigestCtl) -> Result<(SourceIdent, String), DigestError> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let _gate = DIGEST_GATE.lock().unwrap_or_else(|e| e.into_inner());
    let before = capture(p).ok_or_else(|| DigestError::Io("不是可读的文件".into()))?;
    let mut f = open_shared_read(p).map_err(|e| DigestError::Io(e.to_string()))?;
    let total = before.size;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        if ctl.cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::SeqCst)) {
            return Err(DigestError::Cancelled);
        }
        let n = f.read(&mut buf).map_err(|e| DigestError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        done += n as u64;
        DIGEST_BYTES.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
        if let Some(pg) = ctl.progress {
            pg(done, total);
        }
    }
    drop(f);
    if done != total || capture(p).as_ref() != Some(&before) {
        return Err(DigestError::Changed);
    }
    Ok((before, hex::encode(h.finalize())))
}

/// 提交期间固定一个候选文件（Windows 上禁止别人改写、替换、删除；其他平台只靠前后核对）
pub fn pin_path(p: &Path) -> std::io::Result<std::fs::File> {
    open_shared_read(p)
}

/// 导出任务请求的格式版本。持久化在任务里，重试时据此判断能否证明素材来源。
/// 1（或缺失）= 旧版本创建、没有完整来源记录的任务；2 = 带一一对应的源文件身份。
pub const EXPORT_REQUEST_SCHEMA: u64 = 2;

/// 任务请求无法证明来源的原因（缺失、解析失败、不完整都在此阻断，不能退回只查文件存在）。
#[derive(Debug, Clone, PartialEq)]
pub enum RequestProblem {
    /// 旧版本创建的任务（无格式版本或版本过旧）
    Legacy,
    /// 字段缺失、为 null、类型不对或无法解析
    Malformed(String),
    /// 计划里用到的源文件与 guards 不能一一对应（少源、多出、重复、路径或素材不对应）
    Incomplete(String),
}

impl RequestProblem {
    pub fn message(&self) -> String {
        let tail = "为避免导出被替换的素材，不能直接重试。请回到工作台重新选择素材并重新导出（原任务记录仍可查看）";
        match self {
            RequestProblem::Legacy => format!("这是旧版本创建的导出任务，没有完整的素材来源记录。{tail}"),
            RequestProblem::Malformed(w) => format!("导出任务的来源记录损坏（{w}）。{tail}"),
            RequestProblem::Incomplete(w) => format!("导出任务的来源记录不完整（{w}）。{tail}"),
        }
    }
}

/// 校验持久化的导出请求：格式版本、计划可解析、guards 是数组且与计划实际用到的唯一源一一对应（路径与素材 ID 都要对上）。
/// 入队前、点重试前、后台开始读之前都调用；任何一项不满足都阻断，不重新采集当前文件的身份来冒充原素材。
pub fn validate_export_request(req: &serde_json::Value) -> Result<(vm_core::RenderPlan, Vec<Guard>), RequestProblem> {
    match req.get("schema").and_then(|v| v.as_u64()) {
        Some(v) if v >= EXPORT_REQUEST_SCHEMA => {}
        _ => return Err(RequestProblem::Legacy),
    }
    let plan: vm_core::RenderPlan = serde_json::from_value(req.get("plan").cloned().unwrap_or(serde_json::Value::Null))
        .map_err(|e| RequestProblem::Malformed(format!("计划：{e}")))?;
    let g = req.get("guards").ok_or_else(|| RequestProblem::Malformed("缺少 guards".into()))?;
    if !g.is_array() {
        return Err(RequestProblem::Malformed("guards 不是数组".into()));
    }
    let guards: Vec<Guard> = serde_json::from_value(g.clone()).map_err(|e| RequestProblem::Malformed(format!("guards：{e}")))?;
    // 计划实际用到的唯一源：素材 ID → 路径（同一素材必须同一路径）
    let mut need: std::collections::BTreeMap<String, String> = Default::default();
    for s in &plan.segments {
        if let Some(p) = need.insert(s.media_id.clone(), paths::path_key(&s.path)) {
            if p != paths::path_key(&s.path) {
                return Err(RequestProblem::Incomplete(format!("素材 {} 对应了两个路径", s.media_id)));
            }
        }
    }
    if need.is_empty() {
        return Err(RequestProblem::Incomplete("计划里没有源文件".into()));
    }
    let mut seen = std::collections::BTreeSet::new();
    for g in &guards {
        if !seen.insert(g.media_id.clone()) {
            return Err(RequestProblem::Incomplete(format!("素材 {} 的来源重复", g.media_id)));
        }
        match need.get(&g.media_id) {
            None => return Err(RequestProblem::Incomplete(format!("来源 {} 不在计划里", g.media_id))),
            Some(p) if *p != paths::path_key(&g.path) => {
                return Err(RequestProblem::Incomplete(format!("素材 {} 的来源路径与计划不一致", g.media_id)))
            }
            _ => {}
        }
    }
    if let Some(miss) = need.keys().find(|k| !seen.contains(*k)) {
        return Err(RequestProblem::Incomplete(format!("缺少素材 {miss} 的来源（共 {} 个源，只有 {} 条）", need.len(), guards.len())));
    }
    Ok((plan, guards))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, seed: u8, len: usize) {
        let v: Vec<u8> = (0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect();
        std::fs::write(p, v).unwrap();
    }

    #[test]
    fn s3_identity_offline_replaced_changing() {
        let dir = std::env::temp_dir().join(format!("vmident-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.mp4");
        write(&a, 1, 300_000);
        let id = capture(&a).unwrap();
        assert!(check(&id, &a).is_ok(), "稳定源对照组");
        // 原子替换（新文件号）
        let b = dir.join("b.tmp");
        write(&b, 2, 300_000);
        std::fs::rename(&b, &a).unwrap();
        assert!(matches!(check(&id, &a), Err(Mismatch::Replaced(_))));
        // 同文件号整体改写（大小相同、内容不同）
        let id2 = capture(&a).unwrap();
        {
            use std::io::{Seek, SeekFrom, Write};
            let mut f = std::fs::OpenOptions::new().write(true).open(&a).unwrap();
            f.seek(SeekFrom::Start(0)).unwrap();
            let v: Vec<u8> = (0..300_000).map(|i| (i as u8).wrapping_mul(7).wrapping_add(9)).collect();
            f.write_all(&v).unwrap();
        }
        assert!(matches!(check(&id2, &a), Err(Mismatch::Replaced(_))));
        // 末尾追加（仍在写入）
        let id3 = capture(&a).unwrap();
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
            f.write_all(&[0u8; 4096]).unwrap();
        }
        assert!(matches!(check(&id3, &a), Err(Mismatch::Changing(_))));
        std::fs::remove_file(&a).unwrap();
        assert_eq!(check(&id3, &a), Err(Mismatch::Offline));
    }

    #[test]
    fn t2_request_validation_variants() {
        use serde_json::json;
        let p = vm_core::ProjectV1::from_json(include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json")).unwrap();
        let plan = vm_core::RenderPlan::compile(&p).unwrap();
        let mut srcs: Vec<(String, String)> = plan.segments.iter().map(|s| (s.media_id.clone(), s.path.clone())).collect();
        srcs.sort();
        srcs.dedup();
        assert!(srcs.len() >= 2, "多源计划");
        let id = SourceIdent { size: 1, mtime_ms: 1, volume_id: None, file_id: None, content_sig: Some("x".into()) };
        let g = |v: &[(String, String)]| -> serde_json::Value {
            json!(v.iter().map(|(m, p)| Guard { media_id: m.clone(), path: p.clone(), ident: id.clone() }).collect::<Vec<_>>())
        };
        let base = json!({"schema": EXPORT_REQUEST_SCHEMA, "plan": plan, "guards": g(&srcs)});
        // 正对照
        assert!(validate_export_request(&base).is_ok());
        let with = |k: &str, v: serde_json::Value| {
            let mut r = base.clone();
            r[k] = v;
            r
        };
        let mut no_schema = base.clone();
        no_schema.as_object_mut().unwrap().remove("schema");
        let mut no_guards = base.clone();
        no_guards.as_object_mut().unwrap().remove("guards");
        let mut dup = srcs.clone();
        dup.push(srcs[0].clone());
        let mut wrong_path = srcs.clone();
        wrong_path[0].1 = "D:/别处/a.mp4".into();
        let mut extra = srcs.clone();
        extra.push(("zz".into(), "media/zz.mp4".into()));
        let cases: Vec<(&str, serde_json::Value, fn(&RequestProblem) -> bool)> = vec![
            ("legacy_no_schema", no_schema, |e| matches!(e, RequestProblem::Legacy)),
            ("legacy_schema1", with("schema", json!(1)), |e| matches!(e, RequestProblem::Legacy)),
            ("no_guards", no_guards, |e| matches!(e, RequestProblem::Malformed(_))),
            ("null_guards", with("guards", json!(null)), |e| matches!(e, RequestProblem::Malformed(_))),
            ("empty_guards", with("guards", json!([])), |e| matches!(e, RequestProblem::Incomplete(_))),
            ("malformed_guards", with("guards", json!([{"media_id": 3}])), |e| matches!(e, RequestProblem::Malformed(_))),
            ("string_guards", with("guards", json!("abc")), |e| matches!(e, RequestProblem::Malformed(_))),
            ("partial_multi_source", with("guards", g(&srcs[..1])), |e| matches!(e, RequestProblem::Incomplete(_))),
            ("duplicate_source", with("guards", g(&dup)), |e| matches!(e, RequestProblem::Incomplete(_))),
            ("path_not_matching", with("guards", g(&wrong_path)), |e| matches!(e, RequestProblem::Incomplete(_))),
            ("extra_source", with("guards", g(&extra)), |e| matches!(e, RequestProblem::Incomplete(_))),
            ("bad_plan", with("plan", json!({"x": 1})), |e| matches!(e, RequestProblem::Malformed(_))),
        ];
        for (name, req, ok) in cases {
            let e = validate_export_request(&req).expect_err(name);
            assert!(ok(&e), "{name}: {e:?}");
            assert!(e.message().contains("不能直接重试"), "{name}");
        }
    }
}

#[cfg(test)]
mod u3_tests {
    use super::*;
    use vm_core::ProjectV1;
    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");

    fn bytes(tag: u8, n: usize) -> Vec<u8> {
        (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(tag)).collect()
    }
    /// 同路径、同大小（同编码参数）、内容不同（画面条码不同）的 A 与 B
    fn write_a(p: &Path) {
        std::fs::write(p, bytes(0xA0, 300_000)).unwrap();
    }
    fn write_b(p: &Path) {
        std::fs::write(p, bytes(0xB0, 300_000)).unwrap();
    }
    fn one_media(path: &Path) -> ProjectV1 {
        let mut p = ProjectV1::from_json(SAMPLE).unwrap();
        let mid = p.timeline[0].media_id.clone();
        p.timeline.retain(|s| s.media_id == mid);
        for m in p.media.iter_mut() {
            m.path = path.to_string_lossy().to_string();
            m.clip_id = None;
            m.ident = None;
        }
        p
    }
    fn env(tag: &str) -> (std::path::PathBuf, Connection) {
        let d = std::env::temp_dir().join(format!("vmu3-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        let c = crate::db::open(&d.join("t.sqlite")).unwrap();
        (d, c)
    }
    fn plan_ok(p: &ProjectV1, c: &Connection) -> Result<(), String> {
        let (g, un) = trusted_guards(p, c);
        if !un.is_empty() {
            return Err(format!("待核对 {un:?}"));
        }
        check_all(&g).map_err(|(m, e)| format!("{m}: {e:?}"))
    }

    #[test]
    fn u3_six_source_groups() {
        // 1 库内正常
        let (d, c) = env("lib");
        let f = d.join("lib").join("a.mp4");
        write_a(&f);
        let src = crate::scan::add_source(&c, &d.join("lib").to_string_lossy(), "game", "user").unwrap();
        crate::scan::scan_source(&c, &src, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let cid: String = c.query_row("SELECT id FROM clips", [], |r| r.get(0)).unwrap();
        let mut p = one_media(&f);
        p.media.iter_mut().for_each(|m| m.clip_id = Some(cid.clone()));
        assert!(plan_ok(&p, &c).is_ok(), "库内正常");
        // 4 同名未扫描换片：库记录是 A，磁盘已是 B → 拒绝
        write_b(&f);
        assert!(plan_ok(&p, &c).unwrap_err().contains("Replaced"), "同名换片");

        // 2 库外正确登记（用户选中文件 → 只登记这一份）
        let (d, c) = env("outside");
        let f = d.join("out.mp4");
        write_a(&f);
        let t = crate::reconnect::resolve_target(&c, &f.to_string_lossy(), None).unwrap();
        let mut p = one_media(&f);
        p.media.iter_mut().for_each(|m| {
            m.clip_id = Some(t.clip_id.clone());
            m.ident = t.ident.clone();
        });
        assert!(plan_ok(&p, &c).is_ok(), "库外登记后可导出");

        // 3 空 ID：没有身份也没有库记录 → 待核对，不生成计划
        let (d, c) = env("noid");
        let f = d.join("b.mp4");
        write_b(&f);
        let p = one_media(&f);
        let (g, un) = trusted_guards(&p, &c);
        assert!(g.is_empty() && un.len() == 1, "空 ID 列入待核对");

        // 5 空库迁移的旧工程：引用 clip_id 在库里不存在、没有身份；磁盘上是 B → 待核对（修前会把 B 当原件）
        let (d, c) = env("legacy");
        let f = d.join("old.mp4");
        write_b(&f);
        let mut p = one_media(&f);
        p.media.iter_mut().for_each(|m| m.clip_id = Some("clip-from-old-library".into()));
        assert!(plan_ok(&p, &c).unwrap_err().contains("待核对"));
        // 用户明确确认真实源（登记所选文件）→ 身份持久化后可以规划
        let t = crate::reconnect::resolve_target(&c, &f.to_string_lossy(), None).unwrap();
        p.media.iter_mut().for_each(|m| {
            m.clip_id = Some(t.clip_id.clone());
            m.ident = t.ident.clone();
        });
        assert!(plan_ok(&p, &c).is_ok());
        let back = ProjectV1::from_json(&p.to_json_pretty()).unwrap();
        assert!(plan_ok(&back, &c).is_ok(), "保存重开后身份仍在");

        // 6 旧引用带有效身份（便携工程，库里没有）：兼容，文件一致可导出；换片后拒绝
        let (d, c) = env("portable");
        let f = d.join("p.mp4");
        write_a(&f);
        let mut p = one_media(&f);
        let id = capture(&f).unwrap();
        p.media.iter_mut().for_each(|m| m.ident = Some(id.clone()));
        assert!(plan_ok(&p, &c).is_ok(), "便携工程来源可验证");
        write_b(&f);
        assert!(plan_ok(&p, &c).is_err());
    }
}
