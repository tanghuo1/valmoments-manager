//! 画幅：先校正方向，再按 fit 模式把完整画面放进画布。输出总是方形像素。
//! 预览（前端 CSS）和导出（ffmpeg 滤镜）都从这里的 [`Layout`] 取数，保证一致。

use crate::rational::Rational;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// 游戏拉伸：完整画面映射到整个画布（4:3 → 16:9 横向拉宽），setsar=1。
    Stretch,
    /// 等比放入，居中补黑边。
    Contain,
    /// 等比铺满，居中裁切（必须显式选择）。
    Cover,
}

/// 源画面的几何信息（来自 ffprobe）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceGeometry {
    pub width: u32,
    pub height: u32,
    /// 采样宽高比，未知按 1:1。
    pub sar: Rational,
    /// 顺时针旋转角度（0/90/180/270），来自显示矩阵。
    pub rotation: i32,
}

impl SourceGeometry {
    pub fn new(width: u32, height: u32) -> Self {
        SourceGeometry { width, height, sar: Rational::ONE, rotation: 0 }
    }
    fn rot_norm(&self) -> i32 {
        self.rotation.rem_euclid(360)
    }
    /// 方向校正后的 (宽, 高, SAR)。90/270 交换宽高并取 SAR 倒数。
    pub fn oriented(&self) -> (u32, u32, Rational) {
        let sar = if self.sar.num <= 0 { Rational::ONE } else { self.sar };
        match self.rot_norm() {
            90 | 270 => (self.height, self.width, sar.recip().unwrap_or(Rational::ONE)),
            _ => (self.width, self.height, sar),
        }
    }
    /// 显示宽高比 DAR = 宽 × SAR ÷ 高（方向校正后）。
    pub fn dar(&self) -> Rational {
        let (w, h, sar) = self.oriented();
        Rational::new(w as i64, h.max(1) as i64).and_then(|r| r.mul(sar)).unwrap_or(Rational::ONE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CanvasError {
    #[error("画布尺寸必须是正偶数（4:2:0）：{0}×{1}")]
    NotEven(u32, u32),
    #[error("源画面尺寸无效")]
    BadSource,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Result<Self, CanvasError> {
        if width == 0 || height == 0 || width % 2 == 1 || height % 2 == 1 {
            return Err(CanvasError::NotEven(width, height));
        }
        Ok(Canvas { width, height })
    }
    pub fn dar(&self) -> Rational {
        Rational::new(self.width as i64, self.height as i64).unwrap()
    }
}

/// 预设画幅比例。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AspectPreset {
    Wide16x9,
    Classic4x3,
    Vertical9x16,
    /// 原始比例：按源的显示宽高比（已计入 SAR 与旋转）。
    Original,
}

pub const HEIGHT_TIERS: [u32; 4] = [720, 1080, 1440, 2160];

/// 新建游戏拉伸工程的默认画布：以首段正向高度选最近档，同距取较低档。
/// 返回 (画布, 是否放大)。放大需要在界面上明示。
pub fn default_canvas(first: &SourceGeometry, preset: AspectPreset) -> (Canvas, bool) {
    let (_, h, _) = first.oriented();
    let mut best = HEIGHT_TIERS[0];
    for &t in HEIGHT_TIERS.iter() {
        let d = (t as i64 - h as i64).abs();
        let bd = (best as i64 - h as i64).abs();
        if d < bd {
            best = t;
        }
    }
    let (num, den) = match preset {
        AspectPreset::Wide16x9 => (16, 9),
        AspectPreset::Classic4x3 => (4, 3),
        AspectPreset::Vertical9x16 => (9, 16),
        AspectPreset::Original => {
            let c = original_canvas(first, h);
            return (c, c.height > h);
        }
    };
    let canvas = if preset == AspectPreset::Vertical9x16 {
        // 竖屏：以档位作为宽
        let w = best;
        let hh = even_floor((w as u64 * den as u64 / num as u64) as u32);
        Canvas { width: w, height: hh }
    } else {
        let w = even_floor((best as u64 * num as u64 / den as u64) as u32);
        Canvas { width: w, height: best }
    };
    (canvas, best > h)
}

fn even_floor(v: u32) -> u32 {
    v & !1
}

/// 四舍五入到偶数（4:2:0 要求），至少 2。
fn even_round(num: i128, den: i128) -> u32 {
    let v = ((2 * num + den) / (2 * den)) as u32; // 四舍五入
    let e = if v % 2 == 1 { v + 1 } else { v };
    e.max(2)
}

/// 原始比例画布：高度取给定值（偶数），宽度 = 高 × 源 DAR，四舍五入到偶数。
pub fn original_canvas(src: &SourceGeometry, height: u32) -> Canvas {
    let h = (height & !1).max(2);
    let dar = src.dar();
    Canvas { width: even_round(h as i128 * dar.num as i128, dar.den as i128), height: h }
}

/// 给定画幅选择与输出高度，得到唯一的画布。快剪、导出页与工程都走这里，避免各处自行拼尺寸。
pub fn canvas_for(src: &SourceGeometry, preset: AspectPreset, height: Option<u32>) -> Canvas {
    let Some(h) = height.filter(|h| *h >= 2) else {
        return default_canvas(src, preset).0;
    };
    let h = h & !1;
    match preset {
        AspectPreset::Original => original_canvas(src, h),
        AspectPreset::Wide16x9 => Canvas { width: even_round(h as i128 * 16, 9), height: h },
        AspectPreset::Classic4x3 => Canvas { width: even_round(h as i128 * 4, 3), height: h },
        AspectPreset::Vertical9x16 => Canvas { width: h, height: even_round(h as i128 * 16, 9) },
    }
}

/// 显示用比例标签：约分后的 DAR；与常见比例相差 <0.5% 时给常见名（如 1366×768 → 「16:9」，并标约）。
pub fn aspect_label(dar: Rational) -> String {
    const COMMON: &[(i64, i64)] =
        &[(16, 9), (4, 3), (16, 10), (21, 9), (64, 27), (43, 18), (3, 2), (5, 4), (1, 1), (9, 16), (3, 4), (32, 9)];
    let r = Rational::new(dar.num, dar.den).unwrap_or(Rational::ONE);
    if let Some((a, b)) = COMMON.iter().find(|(a, b)| r.num as i128 * *b as i128 == r.den as i128 * *a as i128) {
        return format!("{a}:{b}");
    }
    let v = r.to_f64();
    for (a, b) in COMMON {
        let c = *a as f64 / *b as f64;
        if (v - c).abs() / c < 0.005 {
            return format!("≈{a}:{b}");
        }
    }
    if r.num <= 99 && r.den <= 99 {
        format!("{}:{}", r.num, r.den)
    } else {
        format!("{:.2}:1", v)
    }
}

/// 源画面在画布上的摆放（输出像素坐标）。导出滤镜：scale=scale_w:scale_h,setsar=1,
/// 然后 crop（cover 时）和 pad=canvas:pad_x:pad_y。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub canvas: Canvas,
    pub fit: Fit,
    pub scale_w: u32,
    pub scale_h: u32,
    /// cover 模式下从缩放结果裁切的起点；其他模式为 0。
    pub crop_x: u32,
    pub crop_y: u32,
    /// contain 模式下在画布上的偏移；其他模式为 0。
    pub pad_x: u32,
    pub pad_y: u32,
    /// 是否放大（任何一边的输出像素多于源像素）。
    pub upscaled: bool,
}

pub fn layout(src: &SourceGeometry, canvas: Canvas, fit: Fit) -> Result<Layout, CanvasError> {
    let (w, h, _sar) = src.oriented();
    if w == 0 || h == 0 {
        return Err(CanvasError::BadSource);
    }
    let dar = src.dar();
    let cw = canvas.width as i128;
    let ch = canvas.height as i128;
    let (dn, dd) = (dar.num as i128, dar.den as i128);
    let mut l =
        Layout { canvas, fit, scale_w: canvas.width, scale_h: canvas.height, crop_x: 0, crop_y: 0, pad_x: 0, pad_y: 0, upscaled: false };
    match fit {
        Fit::Stretch => {}
        Fit::Contain => {
            // 最大内接矩形：比较 cw/ch 与 dar
            if cw * dd > ch * dn {
                // 画布更宽 → 高度撑满
                l.scale_h = canvas.height;
                l.scale_w = even_floor(((ch * dn) / dd) as u32).max(2);
            } else {
                l.scale_w = canvas.width;
                l.scale_h = even_floor(((cw * dd) / dn) as u32).max(2);
            }
            l.pad_x = (canvas.width - l.scale_w) / 2;
            l.pad_y = (canvas.height - l.scale_h) / 2;
        }
        Fit::Cover => {
            if cw * dd > ch * dn {
                l.scale_w = canvas.width;
                l.scale_h = (((cw * dd) + dn - 1) / dn) as u32;
                l.scale_h += l.scale_h % 2;
            } else {
                l.scale_h = canvas.height;
                l.scale_w = (((ch * dn) + dd - 1) / dd) as u32;
                l.scale_w += l.scale_w % 2;
            }
            l.crop_x = (l.scale_w - canvas.width) / 2;
            l.crop_y = (l.scale_h - canvas.height) / 2;
        }
    }
    l.upscaled = l.scale_w > w || l.scale_h > h;
    Ok(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r8_original_canvas_and_labels() {
        let sq = |w, h| SourceGeometry::new(w, h);
        // 原生 16:9 不得标成 5:3
        assert_eq!(aspect_label(sq(1920, 1080).dar()), "16:9");
        assert_eq!(aspect_label(sq(1280, 720).dar()), "16:9");
        assert_eq!(aspect_label(sq(960, 720).dar()), "4:3");
        assert_eq!(aspect_label(sq(1440, 1080).dar()), "4:3");
        assert_eq!(aspect_label(sq(1680, 1050).dar()), "16:10");
        assert_eq!(aspect_label(sq(2560, 1080).dar()), "64:27");
        assert_eq!(aspect_label(sq(3440, 1440).dar()), "43:18");
        assert_eq!(aspect_label(sq(1366, 768).dar()), "≈16:9");
        // 非方形像素：720×576 SAR 16:15 → DAR 4:3
        let pal = SourceGeometry { width: 720, height: 576, sar: Rational::new(16, 15).unwrap(), rotation: 0 };
        assert_eq!(aspect_label(pal.dar()), "4:3");
        assert_eq!(original_canvas(&pal, 576), Canvas { width: 768, height: 576 });
        // 旋转：1920×1080 旋转 90 → 9:16
        let rot = SourceGeometry { width: 1920, height: 1080, sar: Rational::ONE, rotation: 90 };
        assert_eq!(aspect_label(rot.dar()), "9:16");
        assert_eq!(canvas_for(&rot, AspectPreset::Original, Some(1920)), Canvas { width: 1080, height: 1920 });
        // 原比例改高度不能被 16:9 重算
        assert_eq!(canvas_for(&sq(960, 720), AspectPreset::Original, Some(1080)), Canvas { width: 1440, height: 1080 });
        assert_eq!(canvas_for(&sq(960, 720), AspectPreset::Wide16x9, Some(1080)), Canvas { width: 1920, height: 1080 });
        assert_eq!(canvas_for(&sq(1680, 1050), AspectPreset::Original, Some(720)), Canvas { width: 1152, height: 720 });
        assert_eq!(canvas_for(&sq(1920, 1080), AspectPreset::Original, None), Canvas { width: 1920, height: 1080 });
        assert_eq!(default_canvas(&sq(960, 720), AspectPreset::Original).0, Canvas { width: 960, height: 720 });
    }

    #[test]
    fn stretch_960x720_to_1280x720() {
        let c = Canvas::new(1280, 720).unwrap();
        let l = layout(&SourceGeometry::new(960, 720), c, Fit::Stretch).unwrap();
        assert_eq!((l.scale_w, l.scale_h, l.pad_x, l.pad_y), (1280, 720, 0, 0));
    }

    #[test]
    fn contain_960x720_has_160px_bars() {
        let c = Canvas::new(1280, 720).unwrap();
        let l = layout(&SourceGeometry::new(960, 720), c, Fit::Contain).unwrap();
        assert_eq!((l.scale_w, l.scale_h, l.pad_x, l.pad_y), (960, 720, 160, 0));
    }

    #[test]
    fn native_16x9_not_restretched() {
        let c = Canvas::new(1280, 720).unwrap();
        for fit in [Fit::Stretch, Fit::Contain] {
            let l = layout(&SourceGeometry::new(1920, 1080), c, fit).unwrap();
            assert_eq!((l.scale_w, l.scale_h, l.pad_x), (1280, 720, 0));
        }
        // 已标记 16:9 的非方形像素（1440×1080, SAR 4:3）只规范化一次
        let g = SourceGeometry { width: 1440, height: 1080, sar: Rational::new(4, 3).unwrap(), rotation: 0 };
        assert_eq!(g.dar(), Rational::new(16, 9).unwrap());
        let l = layout(&g, c, Fit::Contain).unwrap();
        assert_eq!((l.scale_w, l.scale_h, l.pad_x), (1280, 720, 0));
    }

    #[test]
    fn rotation_swaps() {
        let g = SourceGeometry { width: 1920, height: 1080, sar: Rational::ONE, rotation: 90 };
        assert_eq!(g.oriented().0, 1080);
        let c = Canvas::new(1280, 720).unwrap();
        let l = layout(&g, c, Fit::Contain).unwrap();
        assert_eq!(l.scale_h, 720);
        assert_eq!(l.scale_w, 404); // 720*9/16=405 → 向下取偶
    }

    #[test]
    fn default_tiers() {
        let (c, up) = default_canvas(&SourceGeometry::new(960, 720), AspectPreset::Wide16x9);
        assert_eq!((c.width, c.height, up), (1280, 720, false));
        let (c, _) = default_canvas(&SourceGeometry::new(1440, 1080), AspectPreset::Wide16x9);
        assert_eq!((c.width, c.height), (1920, 1080));
        // 900 距 720 和 1080 同为 180，取较低档
        let (c, _) = default_canvas(&SourceGeometry::new(1200, 900), AspectPreset::Wide16x9);
        assert_eq!(c.height, 720);
        let (c, up) = default_canvas(&SourceGeometry::new(640, 480), AspectPreset::Wide16x9);
        assert_eq!((c.height, up), (720, true));
        assert!(Canvas::new(1281, 720).is_err());
    }

    #[test]
    fn cover_crops() {
        let c = Canvas::new(1280, 720).unwrap();
        let l = layout(&SourceGeometry::new(960, 720), c, Fit::Cover).unwrap();
        assert_eq!((l.scale_w, l.scale_h, l.crop_y), (1280, 960, 120));
    }
}
