//! 检索：内存索引（库变化时重建，带版本号），按空白拆词、跨字段取交集；分页 60，排序最后加稳定 ID。
//! 词边界：ASCII 词按单词前缀匹配（ACE 不命中 space）；分辨率 4K 不当作四杀。

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

pub const PAGE: usize = 60;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClipSummary {
    pub id: String,
    pub file_name: String,
    pub path: String,
    pub status: String,
    pub kind: String,
    pub duration_ms: Option<i64>,
    pub size: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub time_ms: Option<i64>,
    pub kills: i64,
    pub kills_manual: bool,
    pub type_name: Option<String>,
    pub agent: Option<String>,
    pub map: Option<String>,
    pub mode: Option<String>,
    pub score: Option<String>,
    pub kda: Option<String>,
    pub won: Option<bool>,
    pub favorite: bool,
    pub tags: Vec<String>,
    pub note: Option<String>,
    pub account_id: Option<String>,
    pub account_alias: Option<String>,
    pub match_key: Option<String>,
    pub media_version: i64,
    pub anchor_ms: Option<i64>,
}

impl ClipSummary {
    pub fn category(&self) -> &'static str {
        match self.kills {
            5 => "5",
            4 => "4",
            3 => "3",
            _ => {
                let t = self.type_name.as_deref().unwrap_or("");
                if t.contains("击杀") {
                    "kill"
                } else if t.contains("死亡") {
                    "death"
                } else {
                    "other"
                }
            }
        }
    }
}

pub fn load(c: &Connection) -> rusqlite::Result<Vec<ClipSummary>> {
    let mut st = c.prepare(
        "SELECT cl.id, cl.file_name, cl.path, cl.status, cl.kind, cl.duration_ms, cl.size, cl.width, cl.height, cl.time_ms,
                COALESCE(a.kills_override, cm.kills_auto, cl.name_kills, 0), a.kills_override IS NOT NULL,
                cm.type_name, m.agent, m.map, m.mode, m.score, m.kda, m.won, COALESCE(a.favorite,0), a.note,
                m.account_id, ac.alias, m.account_id || '/' || m.match_key, cl.media_version, a.anchor_ms,
                (SELECT group_concat(t.name, char(31)) FROM clip_tags ct JOIN tags t ON t.id=ct.tag_id WHERE ct.clip_id=cl.id)
         FROM clips cl
         LEFT JOIN annotations a ON a.clip_id=cl.id
         LEFT JOIN clip_matches cm ON cm.clip_id=cl.id
         LEFT JOIN matches m ON m.id=cm.match_id
         LEFT JOIN accounts ac ON ac.id=m.account_id",
    )?;
    let rows = st.query_map([], |r| {
        let tags: Option<String> = r.get(26)?;
        Ok(ClipSummary {
            id: r.get(0)?,
            file_name: r.get(1)?,
            path: r.get(2)?,
            status: r.get(3)?,
            kind: r.get(4)?,
            duration_ms: r.get(5)?,
            size: r.get(6)?,
            width: r.get(7)?,
            height: r.get(8)?,
            time_ms: r.get::<_, Option<i64>>(9)?.filter(|t| *t > 0),
            kills: r.get(10)?,
            kills_manual: r.get(11)?,
            type_name: r.get(12)?,
            agent: r.get(13)?,
            map: r.get(14)?,
            mode: r.get(15)?,
            score: r.get(16)?,
            kda: r.get(17)?,
            won: r.get::<_, Option<i64>>(18)?.map(|w| w != 0),
            favorite: r.get::<_, i64>(19)? != 0,
            note: r.get(20)?,
            account_id: r.get(21)?,
            account_alias: r.get(22)?,
            match_key: r.get(23)?,
            media_version: r.get(24)?,
            anchor_ms: r.get(25)?,
            tags: tags.map(|t| t.split('\u{1f}').map(String::from).collect()).unwrap_or_default(),
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Query {
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub text: String,
    /// all / fav / 5 / 4 / 3 / kill / death / other
    #[serde(default)]
    pub category: Option<String>,
    /// 最近 N 个本地自然日（含今天）
    #[serde(default)]
    pub days: Option<i64>,
    /// 本地时区相对 UTC 的分钟数（东八区 = 480）
    #[serde(default)]
    pub tz_offset_min: i64,
    #[serde(default)]
    pub won: Option<bool>,
    #[serde(default)]
    pub match_key: Option<String>,
    /// new / old / kills / long / big
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub index_version: u64,
    /// 版本变化时用上一页最后一项重新定位
    #[serde(default)]
    pub after_id: Option<String>,
    #[serde(default = "page")]
    pub limit: usize,
    #[serde(default)]
    pub now_ms: Option<i64>,
    /// 第七轮 A：前端为每次查询分配的请求号，后端原样带回并用于合并各段耗时（不跨进程相减时钟）
    #[serde(default)]
    pub request_id: Option<String>,
}
fn page() -> usize {
    PAGE
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub seq: u64,
    pub items: Vec<ClipSummary>,
    pub total: usize,
    pub counts: std::collections::BTreeMap<String, usize>,
    pub next_offset: Option<usize>,
    pub index_version: u64,
    pub hidden_selected: usize,
    /// 第七轮 A：原样带回请求号（旧前端不发时为空）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// 第七轮 A：后端三段耗时（微秒，单一进程内的单调时钟）。
/// recv = 命令函数入口到拿到索引快照（含读锁等待）；search = 过滤、计数、排序、分页；serialize = 结果写成 JSON 文本。
/// IPC 反序列化发生在命令函数之前，进程内无法单独计时，由前端往返时长减去本三段之和得到（时长相减，不是跨进程时刻相减）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SearchTiming {
    pub request_id: Option<String>,
    pub recv_us: u64,
    pub search_us: u64,
    pub serialize_us: u64,
}

/// 第七轮 A：执行查询并写成 JSON 文本，末尾附 `timing`（三段耗时）。`entered` 为命令函数入口时刻，`ready` 为拿到索引快照的时刻。
/// 输出与 `SearchResult` 的序列化完全相同，只多一个 `timing` 字段（旧前端忽略）。
pub fn search_json(
    index: &[ClipSummary],
    version: u64,
    q: &Query,
    selected: &[String],
    entered: std::time::Instant,
    ready: std::time::Instant,
) -> (String, SearchTiming) {
    let t0 = std::time::Instant::now();
    let r = search(index, version, q, selected);
    let t1 = std::time::Instant::now();
    let mut s = serde_json::to_string(&r).expect("检索结果总能序列化");
    let t2 = std::time::Instant::now();
    let timing = SearchTiming {
        request_id: q.request_id.clone(),
        recv_us: ready.saturating_duration_since(entered).as_micros() as u64,
        search_us: t1.saturating_duration_since(t0).as_micros() as u64,
        serialize_us: t2.saturating_duration_since(t1).as_micros() as u64,
    };
    debug_assert!(s.ends_with('}'));
    s.pop();
    s.push_str(",\"timing\":");
    s.push_str(&serde_json::to_string(&timing).expect("耗时总能序列化"));
    s.push('}');
    (s, timing)
}

pub enum Tok {
    Kills(i64),
    Fav,
    Won(bool),
    Res4k,
    Text(String),
}

pub fn parse_tok(t: &str) -> Tok {
    let l = t.to_lowercase();
    match l.as_str() {
        "三杀" | "3杀" | "3k" | "triple" => Tok::Kills(3),
        "四杀" | "4杀" | "quadra" => Tok::Kills(4),
        "五杀" | "5杀" | "5k" | "ace" | "团灭" | "penta" => Tok::Kills(5),
        "4k" | "2160p" | "uhd" => Tok::Res4k,
        "收藏" => Tok::Fav,
        "胜" | "胜利" | "赢" => Tok::Won(true),
        "负" | "失败" | "输" => Tok::Won(false),
        _ => Tok::Text(l),
    }
}

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty())
}

fn text_match(c: &ClipSummary, t: &str) -> bool {
    let fields = [
        c.agent.as_deref(),
        c.map.as_deref(),
        c.mode.as_deref(),
        c.type_name.as_deref(),
        Some(c.file_name.as_str()),
        c.note.as_deref(),
        c.account_alias.as_deref(),
        c.kda.as_deref(),
    ];
    let ascii = t.is_ascii();
    let hit = |f: &str| {
        let fl = f.to_lowercase();
        if ascii {
            words(&fl).any(|w| w.starts_with(t))
        } else {
            fl.contains(t)
        }
    };
    fields.iter().flatten().any(|f| hit(f)) || c.tags.iter().any(|g| hit(g))
}

fn local_day_start(now_ms: i64, tz_min: i64, days_back: i64) -> i64 {
    let off = tz_min * 60_000;
    let local = now_ms + off;
    let day = local.div_euclid(86_400_000);
    (day - days_back) * 86_400_000 - off
}

pub fn matches(c: &ClipSummary, q: &Query, toks: &[Tok], with_category: bool) -> bool {
    if let Some(mk) = &q.match_key {
        return c.match_key.as_deref() == Some(mk.as_str());
    }
    if with_category {
        match q.category.as_deref() {
            None | Some("all") | Some("") => {}
            Some("fav") => {
                if !c.favorite {
                    return false;
                }
            }
            Some(cat) => {
                if c.category() != cat {
                    return false;
                }
            }
        }
    }
    if let Some(w) = q.won {
        if c.won != Some(w) {
            return false;
        }
    }
    if let Some(n) = q.days.filter(|n| *n > 0) {
        let now = q.now_ms.unwrap_or_else(crate::db::now_ms);
        let start = local_day_start(now, q.tz_offset_min, n - 1);
        if c.time_ms.is_none_or(|t| t < start) {
            return false;
        }
    }
    toks.iter().all(|t| match t {
        Tok::Kills(k) => c.kills == *k,
        Tok::Fav => c.favorite,
        Tok::Won(w) => c.won == Some(*w),
        Tok::Res4k => c.width.unwrap_or(0) >= 3840 || c.height.unwrap_or(0) >= 2160 || text_match(c, "4k"),
        Tok::Text(s) => text_match(c, s),
    })
}

pub fn search(index: &[ClipSummary], version: u64, q: &Query, selected: &[String]) -> SearchResult {
    let toks: Vec<Tok> = q.text.split_whitespace().map(parse_tok).collect();
    let mut counts = std::collections::BTreeMap::new();
    let mut hits: Vec<&ClipSummary> = Vec::new();
    for c in index {
        if matches(c, q, &toks, false) {
            *counts.entry("all".to_string()).or_insert(0) += 1;
            *counts.entry(c.category().to_string()).or_insert(0) += 1;
            if c.favorite {
                *counts.entry("fav".to_string()).or_insert(0) += 1;
            }
            if matches(c, q, &toks, true) {
                hits.push(c);
            }
        }
    }
    let key_time = |c: &ClipSummary| c.time_ms.unwrap_or(0);
    match q.sort.as_deref().unwrap_or("new") {
        "old" => hits.sort_by(|a, b| key_time(a).cmp(&key_time(b)).then(a.id.cmp(&b.id))),
        "kills" => hits.sort_by(|a, b| b.kills.cmp(&a.kills).then(key_time(b).cmp(&key_time(a))).then(a.id.cmp(&b.id))),
        "long" => hits.sort_by(|a, b| b.duration_ms.unwrap_or(0).cmp(&a.duration_ms.unwrap_or(0)).then(a.id.cmp(&b.id))),
        "big" => hits.sort_by(|a, b| b.size.cmp(&a.size).then(a.id.cmp(&b.id))),
        _ => hits.sort_by(|a, b| key_time(b).cmp(&key_time(a)).then(a.id.cmp(&b.id))),
    }
    let mut start = q.offset.min(hits.len());
    if q.index_version != 0 && q.index_version != version {
        if let Some(after) = &q.after_id {
            if let Some(i) = hits.iter().position(|c| &c.id == after) {
                start = i + 1;
            }
        }
    }
    let end = (start + q.limit.max(1)).min(hits.len());
    let shown: std::collections::HashSet<&str> = hits.iter().map(|c| c.id.as_str()).collect();
    SearchResult {
        seq: q.seq,
        items: hits[start..end].iter().map(|c| (*c).clone()).collect(),
        total: hits.len(),
        counts,
        next_offset: if end < hits.len() { Some(end) } else { None },
        index_version: version,
        hidden_selected: selected.iter().filter(|s| !shown.contains(s.as_str())).count(),
        request_id: q.request_id.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn clip(id: &str, agent: &str, map: &str, kills: i64, file: &str, t: i64) -> ClipSummary {
        ClipSummary {
            id: id.into(),
            file_name: file.into(),
            path: file.into(),
            status: "ok".into(),
            kind: "game".into(),
            duration_ms: Some(30000),
            size: 100,
            width: Some(1920),
            height: Some(1080),
            time_ms: Some(t),
            kills,
            kills_manual: false,
            type_name: Some(["", "", "", "三杀时刻", "四杀时刻", "五杀时刻"][kills as usize].into()),
            agent: Some(agent.into()),
            map: Some(map.into()),
            mode: None,
            score: None,
            kda: None,
            won: None,
            favorite: false,
            tags: vec![],
            note: None,
            account_id: None,
            account_alias: None,
            match_key: None,
            media_version: 1,
            anchor_ms: None,
        }
    }
    #[test]
    fn data04_terms() {
        let now = 1_710_100_000_000;
        let idx = vec![
            clip("a", "芮娜", "天枢云网", 3, "a.mp4", now - 1000),
            clip("b", "捷风", "森寒冬港", 4, "space_trip.mp4", now - 2000),
            clip("c", "芮娜", "日落之城", 5, "c_4K.mp4", now - 3 * 86_400_000),
        ];
        let q = |t: &str| Query { text: t.into(), now_ms: Some(now), tz_offset_min: 480, ..Default::default() };
        for t in ["三杀 芮娜", "芮娜 三杀"] {
            let r = search(&idx, 1, &q(t), &[]);
            assert_eq!(r.items.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["a"], "{t}");
        }
        assert_eq!(search(&idx, 1, &q("ace"), &[]).items.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["c"]);
        assert_eq!(search(&idx, 1, &q("space"), &[]).items[0].id, "b");
        // 4K 是分辨率/文件名词，不是四杀
        let r = search(&idx, 1, &q("4K"), &[]);
        assert_eq!(r.items.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["c"]);
        let mut d = q("");
        d.days = Some(1);
        assert_eq!(search(&idx, 1, &d, &[]).total, 2);
        // 计数与结果同条件；隐藏的已选数量
        let mut f = q("芮娜");
        f.category = Some("5".into());
        let r = search(&idx, 1, &f, &["a".into(), "b".into()]);
        assert_eq!(r.total, 1);
        assert_eq!(r.counts["all"], 2);
        assert_eq!(r.hidden_selected, 2);
    }
    #[test]
    fn a_search_json_echoes_request_id_and_three_timings() {
        // 第七轮 A：JSON 与 SearchResult 序列化一致，多出 timing；请求号原样带回；三段耗时来自同一进程单调时钟
        let idx: Vec<ClipSummary> = (0..500).map(|i| clip(&format!("{i:03}"), "芮娜", "x", 3, "f.mp4", 1000 + i)).collect();
        let q = Query { text: "芮娜 三杀".into(), limit: 60, seq: 7, request_id: Some("r-7".into()), ..Default::default() };
        let entered = std::time::Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let ready = std::time::Instant::now();
        let (s, t) = search_json(&idx, 3, &q, &[], entered, ready);
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        let mut plain = serde_json::to_value(search(&idx, 3, &q, &[])).unwrap();
        assert_eq!(v["request_id"], "r-7");
        assert_eq!(v["seq"], 7);
        assert_eq!(v["timing"]["request_id"], "r-7");
        assert!(t.recv_us >= 2000, "接收段包含锁等待：{}", t.recv_us);
        assert_eq!(serde_json::from_value::<SearchTiming>(v["timing"].clone()).unwrap(), t);
        let mut without = v.clone();
        without.as_object_mut().unwrap().remove("timing");
        plain.as_object_mut().unwrap().remove("timing");
        assert_eq!(without, plain, "除 timing 外与原结果逐字段相同");
        // 旧前端不发请求号：结果里不出现 request_id 字段，timing.request_id 为空
        let q0 = Query { text: "芮娜".into(), ..Default::default() };
        let (s0, t0) = search_json(&idx, 3, &q0, &[], ready, ready);
        let v0: serde_json::Value = serde_json::from_str(&s0).unwrap();
        assert!(v0.get("request_id").is_none() && t0.request_id.is_none() && t0.recv_us == 0);
    }

    #[test]
    fn paging_stable_and_relocate() {
        let idx: Vec<ClipSummary> = (0..150).map(|i| clip(&format!("{i:03}"), "芮娜", "x", 3, "f.mp4", 1000)).collect();
        let r1 = search(&idx, 1, &Query { limit: 60, ..Default::default() }, &[]);
        assert_eq!(r1.items.len(), 60);
        assert_eq!(r1.next_offset, Some(60));
        // 版本变化：插入一条更早的，按 after_id 重新定位，不重复
        let mut idx2 = idx.clone();
        idx2.insert(0, clip("000a", "芮娜", "x", 3, "f.mp4", 1000));
        let q =
            Query { offset: 60, index_version: 1, after_id: Some(r1.items.last().unwrap().id.clone()), limit: 60, ..Default::default() };
        let r2 = search(&idx2, 2, &q, &[]);
        assert!(!r1.items.iter().any(|c| r2.items.iter().any(|d| d.id == c.id)));
    }
}
