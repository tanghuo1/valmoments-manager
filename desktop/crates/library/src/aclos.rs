//! MatchSource：国服登录器「无畏时刻」本地记录（v0.26 已在用的对局识别来源）。
//!
//! 来源：%APPDATA%\ACLOS\WonderfulDb\<openid>、WeGameWonderfulDb\<gopenid>（本机文件，客户端每局结束后改写）。
//! 使用条件：本机已登录并开启无畏时刻录制；只读，不改写。
//! 解密：key = sha256(openid).hex[:32]、iv = [:16]，AES-CBC；WeGame 版 key = iv = [:16]。磁盘上为十六进制文本。
//! 可读字段：matches_id、matches_time、agent、map、stats（击杀/死亡/助攻、回合、胜负、模式）、videos（路径、类型、时长、分辨率、is_upload）。
//! 更新时间：文件修改时间；游标 = 各库文件 (名称, 修改时间) 摘要。失败信号：目录缺失、解密失败、JSON 无效（逐条记录错误）。
//! 账号：本地稳定 ID = "aclos:" + sha256(openid) 前 16 位（不保存原始 openid），别名可改。

use crate::mapping;
use crate::matchsync::SourceRecord;
use aes::cipher::{block_padding::NoPadding, BlockDecryptMut, KeyIvInit};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const SOURCE: &str = "aclos";

type Dec128 = cbc::Decryptor<aes::Aes128>;
type Dec256 = cbc::Decryptor<aes::Aes256>;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct PollResult {
    pub records: Vec<SourceRecord>,
    pub cursor: String,
    pub files: Vec<(String, usize, usize)>, // (脱敏文件名, 场次, 视频数)
    pub errors: Vec<String>,
    pub video_dirs: Vec<String>,
}

pub fn db_dirs(home: &Path, appdata: &Path, local: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for base in [appdata.join("ACLOS"), local.join("ACLOS"), home.join("AppData").join("ACLOS")] {
        for sub in ["WonderfulDb", "WeGameWonderfulDb"] {
            let p = base.join(sub);
            if p.is_dir() && !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

pub fn default_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming"));
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Local"));
    db_dirs(&home, &appdata, &local)
}

/// 默认录像目录（存在的才返回）。
pub fn default_clip_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming"));
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Local"));
    [home.join("AppData/ACLOS/aclos-highlight"), appdata.join("ACLOS/aclos-highlight"), local.join("ACLOS/aclos-highlight")]
        .into_iter()
        .filter(|p| p.is_dir())
        .collect()
}

pub fn default_replay_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Local"));
    [local.join("VALORANT/Saved/Demos")].into_iter().filter(|p| p.is_dir()).collect()
}

fn derive(ident: &str, n: usize) -> Vec<u8> {
    let h = hex::encode(Sha256::digest(ident.as_bytes()));
    h.as_bytes()[..n].to_vec()
}

pub fn account_id(openid: &str) -> String {
    format!("aclos:{}", &hex::encode(Sha256::digest(openid.as_bytes()))[..16])
}

/// 解密一份库文件（十六进制文本）。
pub fn decrypt(text: &str, ident: &str) -> Option<Value> {
    let raw: String = text.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if raw.len() < 64 {
        return None;
    }
    let raw = if raw.len() % 2 == 1 { &raw[..raw.len() - 1] } else { &raw[..] };
    let mut data = hex::decode(raw).ok()?;
    data.truncate(data.len() - data.len() % 16);
    let tries: [(Vec<u8>, Vec<u8>); 2] = [(derive(ident, 32), derive(ident, 16)), (derive(ident, 16), derive(ident, 16))];
    for (key, iv) in tries {
        let mut buf = data.clone();
        let ok = if key.len() == 32 {
            Dec256::new_from_slices(&key, &iv).ok().and_then(|d| d.decrypt_padded_mut::<NoPadding>(&mut buf).ok().map(|_| ()))
        } else {
            Dec128::new_from_slices(&key, &iv).ok().and_then(|d| d.decrypt_padded_mut::<NoPadding>(&mut buf).ok().map(|_| ()))
        };
        if ok.is_none() {
            continue;
        }
        let last = *buf.last()? as usize;
        let body: &[u8] = if (1..=16).contains(&last) && buf.len() >= last && buf[buf.len() - last..].iter().all(|b| *b as usize == last) {
            &buf[..buf.len() - last]
        } else {
            let mut e = buf.len();
            while e > 0 && buf[e - 1] == 0 {
                e -= 1;
            }
            &buf[..e]
        };
        if let Ok(v) = serde_json::from_slice::<Value>(body) {
            if v.is_object() {
                return Some(v);
            }
        }
        if let Ok(v) = serde_json::from_str::<Value>(&String::from_utf8_lossy(body)) {
            if v.is_object() {
                return Some(v);
            }
        }
    }
    None
}

/// file:/// URL 或普通路径 → 本地路径字符串。
pub fn to_path(src: &str) -> String {
    let s = src.trim();
    if s.len() >= 5 && s[..5].eq_ignore_ascii_case("file:") {
        let rest = s[5..].trim_start_matches('/');
        let dec = percent_decode(rest);
        if dec.len() >= 2 && dec.as_bytes()[1] == b':' {
            return dec.replace('/', "\\");
        }
        return format!("\\\\{}", dec.replace('/', "\\"));
    }
    s.to_string()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn kills_from_type(t: &str) -> Option<u8> {
    let low = t.to_lowercase();
    if t.contains("五杀") || t.contains("团灭") || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "ace" || w == "5k") {
        Some(5)
    } else if t.contains("四杀") || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "4k") {
        Some(4)
    } else if t.contains("三杀") || low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "3k") {
        Some(3)
    } else if t.trim().is_empty() {
        None
    } else {
        Some(0)
    }
}

/// 把一场对局（解密后的对象）转换成逐视频记录。
pub fn records_from_match(m: &Value, account: &str, revision: i64) -> Vec<SourceRecord> {
    let stats = &m["stats"];
    let agent = match &m["agent"] {
        Value::Object(o) => o.get("agent_name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        Value::String(s) => s.clone(),
        _ => String::new(),
    };
    let map = match &m["map"] {
        Value::Object(o) => mapping::map_cn(
            o.get("map_id").and_then(|v| v.as_str()).unwrap_or(""),
            o.get("map_name").and_then(|v| v.as_str()).unwrap_or(""),
        ),
        Value::String(s) => mapping::map_cn(s, ""),
        _ => String::new(),
    };
    let mode_raw = stats["mode_name"].as_str().or(m["mode"].as_str()).unwrap_or("");
    let mode = {
        let x = mapping::mode_cn(mode_raw);
        if x.is_empty() && !mode_raw.contains('/') {
            mode_raw.to_string()
        } else {
            x
        }
    };
    let kda = match (stats["kills"].as_i64(), stats["deaths"].as_i64()) {
        (Some(k), Some(d)) => Some(format!("{k}/{d}/{}", stats["assists"].as_i64().unwrap_or(0))),
        _ => None,
    };
    let score = match (stats["rounds_won"].as_i64(), stats["rounds_lost"].as_i64()) {
        (Some(a), Some(b)) => Some(format!("{a}:{b}")),
        _ => None,
    };
    let won = stats["has_won"].as_bool();
    let mid = m["matches_id"].as_str().map(String::from).or_else(|| m["matches_id"].as_i64().map(|v| v.to_string()));
    let mtime = m["matches_time"].as_i64();
    let mut out = Vec::new();
    for v in m["videos"].as_array().into_iter().flatten() {
        let src = v["video_src"].as_str().unwrap_or("");
        if src.is_empty() {
            continue;
        }
        let path = to_path(src);
        let t = v["video_type"].as_str().unwrap_or("").trim().to_string();
        let rid =
            format!("{}:{}", mid.clone().unwrap_or_default(), &hex::encode(Sha256::digest(crate::paths::path_key(&path).as_bytes()))[..12]);
        let upload = match &v["is_upload"] {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => Some(n.as_i64().unwrap_or(0) != 0),
            Value::String(s) => Some(matches!(s.trim().to_lowercase().as_str(), "1" | "true" | "yes")),
            _ => None,
        };
        out.push(SourceRecord {
            record_id: rid,
            revision,
            account_id: Some(account.to_string()),
            match_id: mid.clone(),
            video_path: Some(path.clone()),
            time_ms: mtime.or(v["video_time"].as_i64()).filter(|t| *t > 0),
            source: SOURCE.into(),
            agent: if agent.is_empty() { None } else { Some(mapping::agent_cn(&agent)) },
            map: if map.is_empty() { None } else { Some(map.clone()) },
            mode: if mode.is_empty() { None } else { Some(mode.clone()) },
            score: score.clone(),
            kda: kda.clone(),
            won,
            kills: kills_from_type(&t)
                .or_else(|| Some(crate::scan::kills_from_name(&crate::paths::file_name(&path)) as u8))
                .filter(|k| *k > 0)
                .or(Some(0)),
            type_name: if t.is_empty() { None } else { Some(t) },
            is_upload: upload,
        });
    }
    out
}

/// 读取全部本地库文件。同一视频在完整版库和 WeGame 库各有一份时按 record_id 去重（取新者）。
pub fn poll(dirs: &[PathBuf]) -> PollResult {
    let mut res = PollResult::default();
    let mut cursor_parts = Vec::new();
    let mut by_id: std::collections::BTreeMap<String, SourceRecord> = Default::default();
    if dirs.is_empty() {
        res.errors.push("未找到无畏时刻数据目录（未安装国服登录器或未开启录制）".into());
    }
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else {
            res.errors.push(format!("无法读取 {}", d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let p = e.path();
            let Ok(meta) = e.metadata() else { continue };
            if name.starts_with("snapshot") || !meta.is_file() || meta.len() < 128 {
                continue;
            }
            let mt =
                meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
            let masked = account_id(&name);
            cursor_parts.push(format!("{masked}@{mt}"));
            let text = match std::fs::read_to_string(&p) {
                Ok(t) => t,
                Err(err) => {
                    res.errors.push(format!("{masked}：读取失败 {err}"));
                    continue;
                }
            };
            let Some(obj) = decrypt(&text, &name) else {
                res.errors.push(format!("{masked}：无法解密"));
                continue;
            };
            let acc = account_id(&name);
            let (mut nm, mut nv) = (0, 0);
            for (k, v) in obj.as_object().unwrap() {
                if !k.starts_with("key_wonderful_list_") {
                    continue;
                }
                for m in v.as_array().into_iter().flatten() {
                    nm += 1;
                    for r in records_from_match(m, &acc, mt) {
                        nv += 1;
                        if let Some(vp) = &r.video_path {
                            let dir = crate::paths::path_key(vp);
                            let parts: Vec<&str> = dir.rsplitn(3, '\\').collect();
                            if parts.len() == 3 && !res.video_dirs.contains(&parts[2].to_string()) {
                                res.video_dirs.push(parts[2].to_string());
                            }
                        }
                        let keep = by_id.get(&r.record_id).map_or(true, |o| o.revision <= r.revision);
                        if keep {
                            by_id.insert(r.record_id.clone(), r);
                        }
                    }
                }
            }
            res.files.push((masked, nm, nv));
        }
    }
    cursor_parts.sort();
    res.cursor = format!("{:016x}", crate::scan::fxhash(&cursor_parts.join("|")));
    res.records = by_id.into_values().collect();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncryptMut;
    type Enc256 = cbc::Encryptor<aes::Aes256>;

    /// 用与客户端相同的规则加密一份合成记录，验证解密与字段解析（合成数据，不代表真机来源）。
    #[test]
    fn decrypt_and_parse_synthetic() {
        let openid = "synthetic-openid-1";
        let obj = serde_json::json!({"key_wonderful_list_x": [{
            "matches_id": "M-1", "matches_time": 1710000000000i64,
            "agent": {"agent_name": "Reyna"}, "map": {"map_id": "/Game/Maps/Juliett/Juliett"},
            "stats": {"kills": 20, "deaths": 10, "assists": 3, "rounds_won": 13, "rounds_lost": 9, "has_won": true, "mode_name": "/Game/GameModes/Bomb/Competitive"},
            "videos": [{"video_src": "file:///D:/%E7%93%A6/m1/a.mp4", "video_type": "三杀时刻", "video_duration": 30000, "is_upload": 0}]
        }]});
        let plain = serde_json::to_vec(&obj).unwrap();
        let pad = 16 - plain.len() % 16;
        let mut buf = plain.clone();
        buf.extend(std::iter::repeat(pad as u8).take(pad));
        let n = buf.len();
        let enc = Enc256::new_from_slices(&derive(openid, 32), &derive(openid, 16)).unwrap();
        enc.encrypt_padded_mut::<NoPadding>(&mut buf, n).unwrap();
        let text = hex::encode(&buf);
        let v = decrypt(&text, openid).unwrap();
        let recs = records_from_match(&v["key_wonderful_list_x"][0], &account_id(openid), 5);
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.video_path.as_deref(), Some("D:\\瓦\\m1\\a.mp4"));
        assert_eq!(r.agent.as_deref(), Some("芮娜"));
        assert_eq!(r.map.as_deref(), Some("日落之城"));
        assert_eq!(r.mode.as_deref(), Some("竞技模式"));
        assert_eq!(r.won, Some(true));
        assert_eq!(r.kills, Some(3));
        assert_eq!(r.score.as_deref(), Some("13:9"));
        assert!(r.account_id.as_ref().unwrap().starts_with("aclos:"));
        assert!(!r.account_id.as_ref().unwrap().contains(openid));
    }
}
