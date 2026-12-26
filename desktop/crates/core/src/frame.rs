//! 帧定位：基于源视频轨实际帧 PTS 表（显示顺序，VFR 也适用）。
//! I = 当前帧起点；O = 选中末帧的下一显示边界（排他）；末帧的边界 = 流结束。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameIndex {
    /// 显示顺序的帧 PTS（严格递增）。
    pub pts: Vec<i64>,
    /// 流结束 PTS（末帧结束）。
    pub end_pts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRange {
    pub index: usize,
    pub start_pts: i64,
    /// 排他终点（下一帧起点或流结束）。
    pub end_pts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// 覆盖该时刻的帧
    At,
    Next,
    Prev,
}

impl FrameIndex {
    /// 由解码得到的帧 PTS 构造（会排序去重）。end_pts 缺失时用末帧 + 最后一个帧间隔。
    pub fn new(mut pts: Vec<i64>, end_pts: Option<i64>) -> Option<Self> {
        pts.sort_unstable();
        pts.dedup();
        let last = *pts.last()?;
        let end = end_pts.filter(|e| *e > last).unwrap_or_else(|| {
            if pts.len() >= 2 {
                last + (last - pts[pts.len() - 2])
            } else {
                last + 1
            }
        });
        Some(FrameIndex { pts, end_pts: end })
    }

    pub fn len(&self) -> usize {
        self.pts.len()
    }
    pub fn is_empty(&self) -> bool {
        self.pts.is_empty()
    }

    pub fn range(&self, i: usize) -> Option<FrameRange> {
        let start = *self.pts.get(i)?;
        let end = self.pts.get(i + 1).copied().unwrap_or(self.end_pts);
        Some(FrameRange { index: i, start_pts: start, end_pts: end })
    }

    /// 覆盖 t 的帧（start ≤ t < end）；t 早于首帧取首帧，晚于末帧取末帧。
    pub fn at(&self, t: i64) -> FrameRange {
        let i = match self.pts.binary_search(&t) {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => i - 1,
        };
        self.range(i.min(self.pts.len() - 1)).unwrap()
    }

    pub fn resolve(&self, t: i64, step: Step) -> FrameRange {
        let cur = self.at(t);
        match step {
            Step::At => cur,
            Step::Next => self.range((cur.index + 1).min(self.pts.len() - 1)).unwrap(),
            Step::Prev => self.range(cur.index.saturating_sub(1)).unwrap(),
        }
    }

    /// I 点：当前帧起点。
    pub fn mark_in(&self, t: i64) -> i64 {
        self.at(t).start_pts
    }
    /// O 点：当前帧（作为末帧）的下一边界。
    pub fn mark_out(&self, t: i64) -> i64 {
        self.at(t).end_pts
    }
    /// 区间 [in, out) 内的帧数。
    pub fn count_in(&self, in_pts: i64, out_pts: i64) -> usize {
        self.pts.iter().filter(|p| **p >= in_pts && **p < out_pts).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cfr_and_vfr() {
        // 非零起点 + VFR
        let idx = FrameIndex::new(vec![1000, 1500, 2100, 2200, 3000], Some(3500)).unwrap();
        assert_eq!(idx.at(1499).start_pts, 1000);
        assert_eq!(idx.at(1500).index, 1);
        assert_eq!(idx.at(0).index, 0);
        assert_eq!(idx.at(9999).index, 4);
        assert_eq!(idx.resolve(2100, Step::Next).start_pts, 2200);
        assert_eq!(idx.resolve(2150, Step::Prev).start_pts, 1500);
        assert_eq!(idx.mark_in(2150), 2100);
        assert_eq!(idx.mark_out(2150), 2200);
        assert_eq!(idx.mark_out(3200), 3500); // 末帧取流结束
        assert_eq!(idx.count_in(idx.mark_in(1500), idx.mark_out(2200)), 3); // 至少一帧
    }
}
