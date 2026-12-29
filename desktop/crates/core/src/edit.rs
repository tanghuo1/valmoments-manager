//! 可撤销编辑。每个 [`Edit`] 是一次撤销单位（Batch 也是一次）。
//! 修订号 revision 单调递增；调用方带预期修订号，过期返回 StaleRevision，禁止覆盖。

use crate::canvas::Fit;
use crate::project::{pts_serde, MediaRef, OutputSpec, ProjectError, ProjectV1, Segment};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeFix {
    pub segment_id: String,
    #[serde(with = "pts_serde")]
    pub in_pts: i64,
    #[serde(with = "pts_serde")]
    pub out_pts: i64,
}

/// 把旧素材上的半开区间 [in, out) 换算到新素材：先减旧起点得相对时间，按有理数换算到新时间基，
/// 再加新起点；入点向上、出点向下取整到新时间基的刻度（不把源外的帧带进来）。
/// 换算后超出新文件范围或长度为 0 → None（禁止静默截断）。
pub fn rescale_range(old: &MediaRef, new: &MediaRef, in_pts: i64, out_pts: i64) -> Option<(i64, i64)> {
    // ticks_new = rel_old × old.tb / new.tb = rel_old × (on × nd) / (od × nn)
    let (on, od) = (old.time_base.num as i128, old.time_base.den as i128);
    let (nn, nd) = (new.time_base.num as i128, new.time_base.den as i128);
    if on <= 0 || od <= 0 || nn <= 0 || nd <= 0 {
        return None;
    }
    let num = on * nd;
    let den = od * nn;
    let conv = |rel: i128, up: bool| -> i128 {
        let p = rel * num;
        let q = p.div_euclid(den);
        if up && p.rem_euclid(den) != 0 {
            q + 1
        } else {
            q
        }
    };
    let a = conv((in_pts - old.start_pts) as i128, true) + new.start_pts as i128;
    let b = conv((out_pts - old.start_pts) as i128, false) + new.start_pts as i128;
    if a < new.start_pts as i128 || b > new.end_pts() as i128 || b <= a {
        return None;
    }
    Some((a as i64, b as i64))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Edit {
    AddMedia {
        media: MediaRef,
    },
    /// 重连：同 ID 素材换成新文件（调用方已核对流与时长）
    ReplaceMedia {
        media: MediaRef,
    },
    /// 重新连接：素材换成新文件，同时把引用它的每个片段区间换算到新文件的时间基与起点（一次撤销）。
    /// 区间换算不是内容编辑，锁定片段也随之更新。
    Reconnect {
        media: MediaRef,
        ranges: Vec<RangeFix>,
    },
    Insert {
        index: usize,
        segment: Segment,
    },
    Remove {
        segment_id: String,
    },
    Move {
        segment_id: String,
        to_index: usize,
    },
    Reorder {
        order: Vec<String>,
    },
    Split {
        segment_id: String,
        #[serde(with = "pts_serde")]
        at_pts: i64,
        new_id: String,
    },
    SetRange {
        segment_id: String,
        #[serde(with = "pts_serde")]
        in_pts: i64,
        #[serde(with = "pts_serde")]
        out_pts: i64,
    },
    SetFit {
        segment_id: String,
        fit: Fit,
    },
    SetLocked {
        segment_id: String,
        locked: bool,
    },
    Replace {
        segment_id: String,
        media_id: String,
        #[serde(with = "pts_serde")]
        in_pts: i64,
        #[serde(with = "pts_serde")]
        out_pts: i64,
    },
    SetOutput {
        output: OutputSpec,
    },
    Rename {
        name: String,
    },
    Batch {
        edits: Vec<Edit>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("STALE_REVISION：工程已更新到 {current}，请求基于 {expected}")]
    StaleRevision { expected: u64, current: u64 },
    #[error("片段不存在：{0}")]
    NoSegment(String),
    #[error("片段 {0} 已锁定")]
    Locked(String),
    #[error("拆分点必须落在片段内部（至少各留一帧）")]
    BadSplit,
    #[error("排序列表与当前片段不一致")]
    BadOrder,
    #[error("没有可撤销的操作")]
    NothingToUndo,
    #[error("没有可重做的操作")]
    NothingToRedo,
    #[error(transparent)]
    Invalid(#[from] ProjectError),
}

impl EditError {
    pub fn code(&self) -> &'static str {
        match self {
            EditError::StaleRevision { .. } => "STALE_REVISION",
            EditError::Locked(_) => "SEGMENT_LOCKED",
            _ => "INVALID_EDIT",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EditSession {
    project: ProjectV1,
    revision: u64,
    undo: Vec<ProjectV1>,
    redo: Vec<ProjectV1>,
    limit: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct EditResult {
    pub revision: u64,
    pub can_undo: bool,
    pub can_redo: bool,
    pub summary: String,
}

fn idx(p: &ProjectV1, id: &str) -> Result<usize, EditError> {
    p.timeline.iter().position(|s| s.id == id).ok_or_else(|| EditError::NoSegment(id.into()))
}

fn unlocked(p: &ProjectV1, i: usize) -> Result<(), EditError> {
    if p.timeline[i].locked {
        Err(EditError::Locked(p.timeline[i].id.clone()))
    } else {
        Ok(())
    }
}

fn apply_one(p: &mut ProjectV1, e: &Edit) -> Result<String, EditError> {
    Ok(match e {
        Edit::AddMedia { media } => {
            if p.media(&media.id).is_none() {
                p.media.push(media.clone());
            }
            format!("添加素材 {}", media.id)
        }
        Edit::ReplaceMedia { media } => {
            let m = p.media.iter_mut().find(|m| m.id == media.id).ok_or_else(|| EditError::NoSegment(media.id.clone()))?;
            *m = media.clone();
            format!("重连素材 {}", media.id)
        }
        Edit::Reconnect { media, ranges } => {
            let m = p.media.iter_mut().find(|m| m.id == media.id).ok_or_else(|| EditError::NoSegment(media.id.clone()))?;
            *m = media.clone();
            for r in ranges {
                let i = idx(p, &r.segment_id)?;
                if p.timeline[i].media_id != media.id {
                    return Err(EditError::NoSegment(r.segment_id.clone()));
                }
                p.timeline[i].in_pts = r.in_pts;
                p.timeline[i].out_pts = r.out_pts;
            }
            // 每个引用它的片段都必须给出换算后的区间
            let missing = p.timeline.iter().find(|s| s.media_id == media.id && !ranges.iter().any(|r| r.segment_id == s.id));
            if let Some(s) = missing {
                return Err(EditError::NoSegment(s.id.clone()));
            }
            format!("重新连接素材 {}", media.id)
        }
        Edit::Insert { index, segment } => {
            let i = (*index).min(p.timeline.len());
            p.timeline.insert(i, segment.clone());
            format!("插入片段 {}", segment.id)
        }
        Edit::Remove { segment_id } => {
            let i = idx(p, segment_id)?;
            unlocked(p, i)?;
            p.timeline.remove(i);
            format!("移除片段 {segment_id}")
        }
        Edit::Move { segment_id, to_index } => {
            let i = idx(p, segment_id)?;
            unlocked(p, i)?;
            let s = p.timeline.remove(i);
            let j = (*to_index).min(p.timeline.len());
            p.timeline.insert(j, s);
            format!("移动片段 {segment_id} 到 {j}")
        }
        Edit::Reorder { order } => {
            if order.len() != p.timeline.len() {
                return Err(EditError::BadOrder);
            }
            let mut next = Vec::with_capacity(order.len());
            for id in order {
                let i = idx(p, id)?;
                next.push(p.timeline[i].clone());
            }
            let mut seen = std::collections::HashSet::new();
            if !next.iter().all(|s| seen.insert(s.id.clone())) {
                return Err(EditError::BadOrder);
            }
            // 锁定片段保持位置
            for (i, s) in p.timeline.iter().enumerate() {
                if s.locked && next[i].id != s.id {
                    return Err(EditError::Locked(s.id.clone()));
                }
            }
            p.timeline = next;
            "重新排序".into()
        }
        Edit::Split { segment_id, at_pts, new_id } => {
            let i = idx(p, segment_id)?;
            unlocked(p, i)?;
            let s = p.timeline[i].clone();
            if *at_pts <= s.in_pts || *at_pts >= s.out_pts {
                return Err(EditError::BadSplit);
            }
            let mut a = s.clone();
            a.out_pts = *at_pts;
            let mut b = s;
            b.in_pts = *at_pts;
            b.id = new_id.clone();
            p.timeline[i] = a;
            p.timeline.insert(i + 1, b);
            format!("拆分片段 {segment_id}")
        }
        Edit::SetRange { segment_id, in_pts, out_pts } => {
            let i = idx(p, segment_id)?;
            unlocked(p, i)?;
            p.timeline[i].in_pts = *in_pts;
            p.timeline[i].out_pts = *out_pts;
            format!("调整片段 {segment_id} 区间")
        }
        Edit::SetFit { segment_id, fit } => {
            let i = idx(p, segment_id)?;
            unlocked(p, i)?;
            p.timeline[i].fit = *fit;
            format!("片段 {segment_id} 画幅")
        }
        Edit::SetLocked { segment_id, locked } => {
            let i = idx(p, segment_id)?;
            p.timeline[i].locked = *locked;
            format!("{}片段 {segment_id}", if *locked { "锁定" } else { "解锁" })
        }
        Edit::Replace { segment_id, media_id, in_pts, out_pts } => {
            let i = idx(p, segment_id)?;
            unlocked(p, i)?;
            p.timeline[i].media_id = media_id.clone();
            p.timeline[i].in_pts = *in_pts;
            p.timeline[i].out_pts = *out_pts;
            format!("替换片段 {segment_id}")
        }
        Edit::SetOutput { output } => {
            p.output = output.clone();
            "输出设置".into()
        }
        Edit::Rename { name } => {
            p.name = Some(name.clone());
            "重命名".into()
        }
        Edit::Batch { edits } => {
            let mut n = 0;
            for e in edits {
                apply_one(p, e)?;
                n += 1;
            }
            format!("批量 {n} 项")
        }
    })
}

impl EditSession {
    pub fn new(project: ProjectV1) -> Self {
        EditSession { project, revision: 1, undo: Vec::new(), redo: Vec::new(), limit: 200 }
    }
    pub fn project(&self) -> &ProjectV1 {
        &self.project
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    fn check(&self, expected: u64) -> Result<(), EditError> {
        if expected != self.revision {
            return Err(EditError::StaleRevision { expected, current: self.revision });
        }
        Ok(())
    }
    fn result(&self, summary: String) -> EditResult {
        EditResult { revision: self.revision, can_undo: !self.undo.is_empty(), can_redo: !self.redo.is_empty(), summary }
    }

    /// 应用一次可撤销编辑。失败时工程保持原样。
    pub fn apply(&mut self, expected_revision: u64, edit: &Edit) -> Result<EditResult, EditError> {
        self.check(expected_revision)?;
        let mut next = self.project.clone();
        let summary = apply_one(&mut next, edit)?;
        next.validate()?;
        let prev = std::mem::replace(&mut self.project, next);
        self.undo.push(prev);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision += 1;
        Ok(self.result(summary))
    }

    pub fn undo(&mut self, expected_revision: u64) -> Result<EditResult, EditError> {
        self.check(expected_revision)?;
        let prev = self.undo.pop().ok_or(EditError::NothingToUndo)?;
        let cur = std::mem::replace(&mut self.project, prev);
        self.redo.push(cur);
        self.revision += 1;
        Ok(self.result("撤销".into()))
    }

    pub fn redo(&mut self, expected_revision: u64) -> Result<EditResult, EditError> {
        self.check(expected_revision)?;
        let next = self.redo.pop().ok_or(EditError::NothingToRedo)?;
        let cur = std::mem::replace(&mut self.project, next);
        self.undo.push(cur);
        self.revision += 1;
        Ok(self.result("重做".into()))
    }
}

#[cfg(test)]
mod s4_tests {
    use super::*;
    use crate::rational::Rational;

    fn media(tb: (i64, i64), start: i64, dur: i64) -> MediaRef {
        let j = format!(
            r#"{{"id":"m1","path":"a.mp4","width":1920,"height":1080,"sar":[1,1],"time_base":[{},{}],
            "start_pts":"{}","duration_pts":"{}","fps":[60,1],"video_stream":0,"audio_stream":1}}"#,
            tb.0, tb.1, start, dur
        );
        serde_json::from_str(&j).unwrap()
    }

    #[test]
    fn s4_rescale_between_time_bases() {
        // 旧 1/90000，[90000,180000) = 第 1～2 秒；新 1/30000 → [30000,60000)，不是直接搬数字（那会变成第 3～6 秒）
        let old = media((1, 90000), 0, 900000);
        let new = media((1, 30000), 0, 300000);
        assert_eq!(rescale_range(&old, &new, 90000, 180000), Some((30000, 60000)));
        // 非零起点：旧起点 9000（0.1 s），新起点 1500（0.05 s）
        let old = media((1, 90000), 9000, 900000);
        let new = media((1, 30000), 1500, 300000);
        assert_eq!(rescale_range(&old, &new, 99000, 189000), Some((31500, 61500)));
        // 不能整除：入点向上、出点向下
        let old = media((1, 90000), 0, 900000);
        let new = media((1001, 60000), 0, 600);
        let (a, b) = rescale_range(&old, &new, 90001, 179999).unwrap();
        let sec = |t: i64| t as f64 * 1001.0 / 60000.0;
        assert!(sec(a) >= 90001.0 / 90000.0 && sec(a) - 90001.0 / 90000.0 < 1001.0 / 60000.0);
        assert!(sec(b) <= 179999.0 / 90000.0 && 179999.0 / 90000.0 - sec(b) < 1001.0 / 60000.0);
        // 新文件太短 → 拒绝，不截断
        let short = media((1, 30000), 0, 45000);
        assert_eq!(rescale_range(&old, &short, 90000, 180000), None);
        let _ = Rational::ONE;
    }

    #[test]
    fn s4_reconnect_is_one_undo_and_updates_locked() {
        let mut p: ProjectV1 = ProjectV1::from_json(include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json")).unwrap();
        let mid = p.timeline[0].media_id.clone();
        p.timeline[0].locked = true;
        let refs: Vec<String> = p.timeline.iter().filter(|s| s.media_id == mid).map(|s| s.id.clone()).collect();
        let mut s = EditSession::new(p.clone());
        let old = s.project().media(&mid).unwrap().clone();
        let mut new = old.clone();
        new.path = "moved.mp4".into();
        let ranges: Vec<RangeFix> = s
            .project()
            .timeline
            .iter()
            .filter(|x| x.media_id == mid)
            .map(|x| RangeFix { segment_id: x.id.clone(), in_pts: x.in_pts, out_pts: x.out_pts })
            .collect();
        // 缺一段区间 → 拒绝，工程不变
        if ranges.len() > 1 {
            let r = s.apply(1, &Edit::Reconnect { media: new.clone(), ranges: ranges[..1].to_vec() });
            assert!(r.is_err());
        }
        let r = s.apply(1, &Edit::Reconnect { media: new.clone(), ranges }).unwrap();
        assert_eq!(s.project().media(&mid).unwrap().path, "moved.mp4");
        assert!(!refs.is_empty());
        s.undo(r.revision).unwrap();
        assert_eq!(s.project(), &p, "一次撤销回到原引用");
    }
}

#[cfg(test)]
mod s6_s9_tests {
    use super::*;
    use crate::plan::RenderPlan;
    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");

    #[test]
    fn s6_removed_or_replaced_media_is_not_a_dependency() {
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        let ids: Vec<String> = p.timeline.iter().map(|s| s.media_id.clone()).collect();
        let (a, b) = (ids[0].clone(), ids[1].clone());
        // 移除 B 的片段：B 仍在 media（可撤销），但不再是依赖，计划里也没有 B 的路径
        let mut s = EditSession::new(p.clone());
        let bseg: Vec<String> = s.project().timeline.iter().filter(|x| x.media_id == b).map(|x| x.id.clone()).collect();
        let mut rev = 1;
        for id in &bseg {
            rev = s.apply(rev, &Edit::Remove { segment_id: id.clone() }).unwrap().revision;
        }
        assert!(s.project().media(&b).is_some());
        assert!(!s.project().used_media_ids().contains(&b));
        let bpath = p.media(&b).unwrap().path.clone();
        let plan = RenderPlan::compile(s.project()).unwrap();
        assert!(plan.segments.iter().all(|x| x.path != bpath));
        // 撤销后 B 恢复为依赖
        for _ in &bseg {
            rev = s.undo(rev).unwrap().revision;
        }
        assert!(s.project().used_media_ids().contains(&b));
        // 用 A 替换 B 的片段：B 不再是依赖；B 仍被另一段引用时仍是依赖
        let mut s = EditSession::new(p.clone());
        let seg_b = bseg[0].clone();
        let am = p.media(&a).unwrap().clone();
        s.apply(1, &Edit::Replace { segment_id: seg_b, media_id: a.clone(), in_pts: am.start_pts, out_pts: am.end_pts() }).unwrap();
        assert_eq!(s.project().used_media_ids().contains(&b), bseg.len() > 1);
    }

    #[test]
    fn s9_add_and_replace_is_one_undo_and_atomic() {
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        let target = p.timeline[0].id.clone();
        let mut nm = p.media[0].clone();
        nm.id = "m-new".into();
        nm.path = "new.mp4".into();
        let batch = Edit::Batch {
            edits: vec![
                Edit::AddMedia { media: nm.clone() },
                Edit::Replace { segment_id: target.clone(), media_id: "m-new".into(), in_pts: nm.start_pts, out_pts: nm.end_pts() },
            ],
        };
        let mut s = EditSession::new(p.clone());
        let r = s.apply(1, &batch).unwrap();
        assert_eq!(s.project().timeline.len(), p.timeline.len(), "没有多出的中间片段");
        assert_eq!(s.project().timeline[0].media_id, "m-new");
        let r = s.undo(r.revision).unwrap();
        assert_eq!(s.project(), &p, "一次撤销回到 A");
        s.redo(r.revision).unwrap();
        assert_eq!(s.project().timeline[0].media_id, "m-new", "一次重做回到 B");
        // 锁定片段：整批失败，工程保持原快照（新素材也没加进去）
        let mut locked = p.clone();
        locked.timeline[0].locked = true;
        let mut s = EditSession::new(locked.clone());
        assert!(s.apply(1, &batch).is_err());
        assert_eq!(s.project(), &locked);
        assert!(!s.can_undo());
        // 修订号冲突
        let mut s = EditSession::new(p.clone());
        assert!(matches!(s.apply(7, &batch), Err(EditError::StaleRevision { .. })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");

    #[test]
    fn edits_undo_back_to_original() {
        let orig = ProjectV1::from_json(SAMPLE).unwrap();
        let mut s = EditSession::new(orig.clone());
        let r = s.apply(1, &Edit::Split { segment_id: "seg-1".into(), at_pts: 1_000_000, new_id: "seg-1b".into() }).unwrap();
        assert_eq!(s.project().timeline.len(), 4);
        let r = s.apply(r.revision, &Edit::Move { segment_id: "seg-3".into(), to_index: 0 }).unwrap();
        let r = s.apply(r.revision, &Edit::SetRange { segment_id: "seg-2".into(), in_pts: 420000, out_pts: 900000 }).unwrap();
        // 过期修订被拒
        assert!(matches!(s.apply(1, &Edit::Rename { name: "x".into() }), Err(EditError::StaleRevision { .. })));
        let mut rev = r.revision;
        for _ in 0..3 {
            rev = s.undo(rev).unwrap().revision;
        }
        assert_eq!(s.project(), &orig);
        assert!(s.undo(rev).is_err());
        rev = s.redo(rev).unwrap().revision;
        assert_eq!(s.project().timeline.len(), 4);
        let _ = rev;
    }

    #[test]
    fn locked_segments_protected() {
        let mut s = EditSession::new(ProjectV1::from_json(SAMPLE).unwrap());
        let r = s.apply(1, &Edit::SetLocked { segment_id: "seg-2".into(), locked: true }).unwrap();
        assert!(matches!(s.apply(r.revision, &Edit::Remove { segment_id: "seg-2".into() }), Err(EditError::Locked(_))));
        assert!(s.apply(r.revision, &Edit::Reorder { order: vec!["seg-3".into(), "seg-2".into(), "seg-1".into()] }).is_ok());
        let r2 = s.revision();
        assert!(matches!(
            s.apply(r2, &Edit::Reorder { order: vec!["seg-2".into(), "seg-3".into(), "seg-1".into()] }),
            Err(EditError::Locked(_))
        ));
    }

    #[test]
    fn invalid_edit_keeps_project() {
        let orig = ProjectV1::from_json(SAMPLE).unwrap();
        let mut s = EditSession::new(orig.clone());
        assert!(s.apply(1, &Edit::SetRange { segment_id: "seg-1".into(), in_pts: 5, out_pts: 5 }).is_err());
        assert_eq!(s.project(), &orig);
        assert_eq!(s.revision(), 1);
    }
}
