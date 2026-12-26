//! 模板 v1：按槽位从候选素材里选片，以事件锚点前后秒数截取。
//! 规则：手工锁定优先；排重后优先不同对局 → 已确认锚点 → 收藏 → 素材 ID 稳定排序。
//! 越界时向另一端平移补足；素材太短或没有锚点 → 留空待确认，绝不编造。

use crate::canvas::Fit;
use crate::project::{MediaRef, Provenance, ProjectV1, Segment, TemplateProvenance, Transition, OutputSpec};
use crate::rational::Rational;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// 需要的击杀数（精确匹配）；None = 任意（按击杀数从高到低挑）。
    #[serde(default)]
    pub required_kills: Option<u8>,
    pub before_sec: i64,
    pub after_sec: i64,
    #[serde(default = "cut")]
    pub transition: String,
}
fn cut() -> String {
    "cut".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SlotOrder {
    /// 按槽位顺序（击杀速剪）
    #[default]
    Slots,
    /// 最高亮点开场，其余按时间（高光回顾）
    BestFirstThenTime,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemplateV1 {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub slots: Vec<Slot>,
    #[serde(default = "anchor")]
    pub anchor: String,
    #[serde(default = "ask")]
    pub missing: String,
    #[serde(default)]
    pub allow_duplicate: bool,
    #[serde(default = "yes")]
    pub prefer_distinct_match: bool,
    #[serde(default = "yes")]
    pub respect_user_locks: bool,
    #[serde(default = "fit")]
    pub fit: String,
    pub output_fps: Rational,
    #[serde(default)]
    pub order: SlotOrder,
}
fn anchor() -> String {
    "anchor_sec".into()
}
fn ask() -> String {
    "ask".into()
}
fn yes() -> bool {
    true
}
fn fit() -> String {
    "stretch_to_16_9".into()
}

pub const KILLS_18: &str = include_str!("../../../tests/fixtures/valmoments/kills-18.template.json");

/// 内置三种模板。击杀速剪用固定样例原文。
pub fn builtin_templates() -> Vec<TemplateV1> {
    let kills: TemplateV1 = serde_json::from_str(KILLS_18).expect("内置模板");
    let review = TemplateV1 {
        version: 1,
        id: "highlight-review".into(),
        name: "高光回顾".into(),
        slots: [13, 11, 12, 10]
            .iter()
            .map(|&l| Slot { required_kills: None, before_sec: l - 3, after_sec: 3, transition: cut() })
            .collect(),
        anchor: anchor(),
        missing: ask(),
        allow_duplicate: false,
        prefer_distinct_match: true,
        respect_user_locks: true,
        fit: fit(),
        output_fps: Rational::int(60),
        order: SlotOrder::BestFirstThenTime,
    };
    let clutch = TemplateV1 {
        version: 1,
        id: "clutch-closeup".into(),
        name: "残局特写".into(),
        slots: vec![Slot { required_kills: None, before_sec: 18, after_sec: 6, transition: cut() }],
        anchor: anchor(),
        missing: ask(),
        allow_duplicate: false,
        prefer_distinct_match: true,
        respect_user_locks: true,
        fit: fit(),
        output_fps: Rational::int(60),
        order: SlotOrder::Slots,
    };
    vec![kills, review, clutch]
}

/// 模板候选素材。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub media: MediaRef,
    /// 显示用击杀数（人工覆盖优先，0 有效）。
    pub kills: u8,
    /// (账号, 规范化对局) 键；None 表示未知，不参与"不同对局"判断。
    pub match_key: Option<String>,
    /// 事件锚点（相对素材开头的秒数）。
    pub anchor_sec: Option<Rational>,
    pub anchor_confirmed: bool,
    pub favorite: bool,
    pub time_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotStatus {
    Filled,
    Locked,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotResult {
    pub slot: usize,
    pub status: SlotStatus,
    pub media_id: Option<String>,
    pub reason: String,
    pub range_sec: Option<(Rational, Rational)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Draft {
    pub project: ProjectV1,
    pub slots: Vec<SlotResult>,
    pub complete: bool,
}

fn sec_to_pts(m: &MediaRef, sec: Rational) -> Option<i64> {
    // pts = start_pts + sec / time_base，四舍五入到整数 PTS
    let v = sec.div(m.time_base).ok()?.round_half_up();
    v.checked_add(m.start_pts)
}

/// 由锚点计算区间（相对素材开头的秒数）；素材不够长返回 None。
pub fn slot_range(m: &MediaRef, anchor: Rational, slot: &Slot) -> Option<(Rational, Rational)> {
    let dur = m.time_base.mul_int(m.duration_pts).ok()?;
    let len = Rational::int(slot.before_sec + slot.after_sec);
    if len > dur || !len.is_positive() {
        return None;
    }
    let mut a = anchor.sub(Rational::int(slot.before_sec)).ok()?;
    let mut b = anchor.add(Rational::int(slot.after_sec)).ok()?;
    if a < Rational::ZERO {
        b = b.sub(a).ok()?;
        a = Rational::ZERO;
    }
    if b > dur {
        a = a.sub(b.sub(dur).ok()?).ok()?;
        b = dur;
    }
    Some((a, b))
}

/// 生成草稿。`base` 为已有工程（重跑时传入，锁定片段按位置保留），结果总是新工程，不改 base。
pub fn draft(
    t: &TemplateV1,
    candidates: &[Candidate],
    base: Option<&ProjectV1>,
    new_id: &str,
    output: OutputSpec,
) -> Draft {
    let fit = if t.fit == "contain" { Fit::Contain } else { Fit::Stretch };
    let mut used_media: HashSet<String> = HashSet::new();
    let mut used_match: HashSet<String> = HashSet::new();
    let mut slots_out = Vec::new();
    let mut segs: Vec<Option<Segment>> = vec![None; t.slots.len()];
    let mut media: BTreeMap<String, MediaRef> = BTreeMap::new();

    // 1) 锁定片段原样保留
    if let (Some(b), true) = (base, t.respect_user_locks) {
        for (i, s) in b.timeline.iter().enumerate() {
            if s.locked && i < segs.len() {
                if let Some(m) = b.media(&s.media_id) {
                    media.insert(m.id.clone(), m.clone());
                    used_media.insert(m.id.clone());
                    if let Some(c) = candidates.iter().find(|c| c.media.id == m.id) {
                        if let Some(k) = &c.match_key {
                            used_match.insert(k.clone());
                        }
                    }
                }
                segs[i] = Some(s.clone());
            }
        }
    }

    for (i, slot) in t.slots.iter().enumerate() {
        if let Some(s) = &segs[i] {
            slots_out.push(SlotResult {
                slot: i,
                status: SlotStatus::Locked,
                media_id: Some(s.media_id.clone()),
                reason: "锁定片段保持原位置和区间".into(),
                range_sec: None,
            });
            continue;
        }
        let mut pool: Vec<&Candidate> = candidates
            .iter()
            .filter(|c| slot.required_kills.map_or(true, |k| c.kills == k))
            .filter(|c| t.allow_duplicate || !used_media.contains(&c.media.id))
            .collect();
        let had_kind = !pool.is_empty();
        pool.retain(|c| c.anchor_sec.is_some());
        pool.sort_by(|a, b| {
            let da = a.match_key.as_ref().map_or(false, |k| used_match.contains(k));
            let db = b.match_key.as_ref().map_or(false, |k| used_match.contains(k));
            let key = |c: &Candidate, dup: bool| {
                (
                    t.prefer_distinct_match && dup,
                    !c.anchor_confirmed,
                    !c.favorite,
                    std::cmp::Reverse(if slot.required_kills.is_none() { c.kills } else { 0 }),
                )
            };
            key(a, da).cmp(&key(b, db)).then_with(|| a.media.id.cmp(&b.media.id))
        });
        let mut chosen = None;
        for c in pool {
            if let Some(r) = slot_range(&c.media, c.anchor_sec.unwrap(), slot) {
                chosen = Some((c, r));
                break;
            }
        }
        match chosen {
            Some((c, (a, b))) => {
                let m = &c.media;
                let (Some(ip), Some(op)) = (sec_to_pts(m, a), sec_to_pts(m, b)) else { continue };
                used_media.insert(m.id.clone());
                if let Some(k) = &c.match_key {
                    used_match.insert(k.clone());
                }
                media.insert(m.id.clone(), m.clone());
                segs[i] = Some(Segment {
                    id: format!("{new_id}-s{}", i + 1),
                    media_id: m.id.clone(),
                    in_pts: ip,
                    out_pts: op,
                    fit,
                    speed: Rational::ONE,
                    locked: false,
                    transition: Transition::Cut,
                    effects: vec![],
                    extra: BTreeMap::new(),
                });
                slots_out.push(SlotResult {
                    slot: i,
                    status: SlotStatus::Filled,
                    media_id: Some(m.id.clone()),
                    reason: format!(
                        "{}，锚点 {}",
                        slot.required_kills.map_or("最高击杀".to_string(), |k| format!("{k} 杀")),
                        if c.anchor_confirmed { "已确认" } else { "待确认" }
                    ),
                    range_sec: Some((a, b)),
                });
            }
            None => slots_out.push(SlotResult {
                slot: i,
                status: SlotStatus::Missing,
                media_id: None,
                reason: if had_kind {
                    "候选素材缺少事件锚点或时长不足，请补选或手动标记".into()
                } else {
                    format!(
                        "缺少{}素材，请补选",
                        slot.required_kills.map_or("可用".to_string(), |k| format!(" {k} 杀"))
                    )
                },
                range_sec: None,
            }),
        }
    }

    let mut timeline: Vec<(usize, Segment)> =
        segs.into_iter().enumerate().filter_map(|(i, s)| s.map(|s| (i, s))).collect();
    if t.order == SlotOrder::BestFirstThenTime && timeline.len() > 1 {
        let info = |s: &Segment| candidates.iter().find(|c| c.media.id == s.media_id);
        let best = timeline
            .iter()
            .enumerate()
            .max_by_key(|(_, (_, s))| (info(s).map_or(0, |c| c.kills), std::cmp::Reverse(s.media_id.clone())))
            .map(|(i, _)| i)
            .unwrap();
        let first = timeline.remove(best);
        timeline.sort_by_key(|(_, s)| (info(s).and_then(|c| c.time_ms).unwrap_or(i64::MAX), s.media_id.clone()));
        timeline.insert(0, first);
    }
    let complete = slots_out.iter().all(|s| s.status != SlotStatus::Missing);
    let project = ProjectV1 {
        version: 1,
        id: new_id.into(),
        name: Some(t.name.clone()),
        media: media.into_values().collect(),
        timeline: timeline.into_iter().map(|(_, s)| s).collect(),
        output,
        provenance: Provenance {
            source: "template".into(),
            synthetic: false,
            template: Some(TemplateProvenance {
                id: t.id.clone(),
                version: t.version,
                generated_from: base.map(|b| b.id.clone()),
            }),
            extra: BTreeMap::new(),
        },
        extra: BTreeMap::new(),
    };
    Draft { project, slots: slots_out, complete }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::RenderPlan;

    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");
    const MANIFEST: &str = include_str!("../../../tests/fixtures/valmoments/legacy-manifest.json");
    const EXPECTED: &str = include_str!("../../../tests/fixtures/valmoments/expected.json");

    fn candidates() -> Vec<Candidate> {
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        let man: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        man["clips"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                let id = c["id"].as_str().unwrap();
                let kills = c["kills_override"].as_u64().or(c["kills"].as_u64()).unwrap() as u8;
                Candidate {
                    media: p.media(id).unwrap().clone(),
                    kills,
                    match_key: Some(c["match_id"].as_str().unwrap().into()),
                    anchor_sec: c["anchor_sec"].as_i64().map(Rational::int),
                    anchor_confirmed: c["anchor_source"] == "manual",
                    favorite: c["is_favorite"].as_bool().unwrap(),
                    time_ms: c["time_ms"].as_i64(),
                }
            })
            .collect()
    }

    #[test]
    fn kills18_matches_expected() {
        let t = &builtin_templates()[0];
        let out = OutputSpec::default_for(crate::canvas::Canvas::new(1280, 720).unwrap());
        let d = draft(t, &candidates(), None, "draft-1", out);
        assert!(d.complete);
        let exp: serde_json::Value = serde_json::from_str(EXPECTED).unwrap();
        let ranges: Vec<(i64, i64)> = d.slots.iter().map(|s| {
            let (a, b) = s.range_sec.unwrap();
            (a.num / a.den, b.num / b.den)
        }).collect();
        let want: Vec<(i64, i64)> = exp["template"]["source_ranges_sec"].as_array().unwrap().iter()
            .map(|r| (r[0].as_i64().unwrap(), r[1].as_i64().unwrap())).collect();
        assert_eq!(ranges, want);
        let ids: Vec<&str> = d.project.timeline.iter().map(|s| s.media_id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
        let plan = RenderPlan::compile(&d.project).unwrap();
        assert_eq!(plan.total_frames, 1080);
        assert_eq!(plan.first_frame_indices(), vec![0, 360, 660]);
    }

    #[test]
    fn locked_kept_and_missing_reported() {
        let t = &builtin_templates()[0];
        let out = OutputSpec::default_for(crate::canvas::Canvas::new(1280, 720).unwrap());
        let first = draft(t, &candidates(), None, "draft-1", out.clone());
        let mut manual = first.project.clone();
        manual.timeline[1].locked = true;
        manual.timeline[1].in_pts -= 60000; // 人工调整过第二段
        let before = manual.clone();
        // 去掉未锁定的第三个候选（c）再跑
        let cands: Vec<Candidate> = candidates().into_iter().filter(|c| c.media.id != "c").collect();
        let d = draft(t, &cands, Some(&manual), "draft-2", out.clone());
        assert!(!d.complete);
        assert_eq!(d.slots[1].status, SlotStatus::Locked);
        assert_eq!(d.slots[2].status, SlotStatus::Missing);
        assert_eq!(d.project.timeline[1], manual.timeline[1]);
        assert_eq!(manual, before, "原工程不变");
        // 补齐后锁定项仍保留
        let d = draft(t, &candidates(), Some(&manual), "draft-3", out);
        assert!(d.complete);
        assert_eq!(d.project.timeline[1], manual.timeline[1]);
        assert_eq!(d.project.provenance.template.as_ref().unwrap().generated_from.as_deref(), Some("draft-1"));
    }

    #[test]
    fn no_anchor_is_pending_not_invented() {
        let t = &builtin_templates()[0];
        let mut c = candidates();
        c[0].anchor_sec = None;
        let d = draft(t, &c, None, "d", OutputSpec::default_for(crate::canvas::Canvas::new(1280, 720).unwrap()));
        assert_eq!(d.slots[0].status, SlotStatus::Missing);
    }
}
