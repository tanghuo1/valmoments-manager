//! 可撤销编辑。每个 [`Edit`] 是一次撤销单位（Batch 也是一次）。
//! 修订号 revision 单调递增；调用方带预期修订号，过期返回 StaleRevision，禁止覆盖。

use crate::canvas::Fit;
use crate::project::{pts_serde, MediaRef, OutputSpec, ProjectError, ProjectV1, Segment};
use serde::{Deserialize, Serialize};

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
