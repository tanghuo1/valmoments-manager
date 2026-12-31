//! 校准片生成与识别（测试工具专用，不进基础安装包）。
//!
//! 画面：每片不同底色；四角不同颜色方块（左上红、右上绿、左下蓝、右下黄）；中央白色圆环；
//! 中部一行 24 个黑白条码块：bit0..15 = 源帧号，bit16..19 = 片号（a=1,b=2,c=3…），bit20..23 = 固定 1010；
//! 左上方另有人眼可读的「片号 + 帧号」点阵数字。每整秒第一帧在底部中央亮白色闪光块，
//! 同时音频双声道 1 kHz 脉冲 30 ms（A、B 有声；C 无音轨）。

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

pub struct Spec {
    pub id: char,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub seconds: u32,
    pub bg: (u8, u8, u8),
    pub audio: bool,
    pub gop: u32,
}

pub fn clip_code(id: char) -> u32 {
    (id as u32 - 'a' as u32 + 1) & 0xF
}

fn rgb2yuv(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let (r, g, b) = (r as f32, g as f32, b as f32);
    let y = 16.0 + 0.257 * r + 0.504 * g + 0.098 * b;
    let u = 128.0 - 0.148 * r - 0.291 * g + 0.439 * b;
    let v = 128.0 + 0.439 * r - 0.368 * g - 0.071 * b;
    (y.round() as u8, u.round() as u8, v.round() as u8)
}

pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

impl Frame {
    fn new(w: usize, h: usize, c: (u8, u8, u8)) -> Self {
        let (y, u, v) = rgb2yuv(c.0, c.1, c.2);
        Frame { w, h, y: vec![y; w * h], u: vec![u; w * h / 4], v: vec![v; w * h / 4] }
    }
    fn rect(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, c: (u8, u8, u8)) {
        let (yy, uu, vv) = rgb2yuv(c.0, c.1, c.2);
        let (x1, y1) = (x1.min(self.w), y1.min(self.h));
        for y in y0..y1 {
            self.y[y * self.w + x0..y * self.w + x1].fill(yy);
        }
        for y in (y0 / 2)..(y1 / 2) {
            let row = y * self.w / 2;
            self.u[row + x0 / 2..row + x1 / 2].fill(uu);
            self.v[row + x0 / 2..row + x1 / 2].fill(vv);
        }
    }
    fn ring(&mut self, cx: f32, cy: f32, r: f32, t: f32) {
        let (yy, uu, vv) = rgb2yuv(255, 255, 255);
        let (x0, x1) = ((cx - r - t) as usize, (cx + r + t) as usize + 1);
        let (y0, y1) = ((cy - r - t) as usize, (cy + r + t) as usize + 1);
        for y in y0..y1.min(self.h) {
            for x in x0..x1.min(self.w) {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                if (d - r).abs() <= t / 2.0 {
                    self.y[y * self.w + x] = yy;
                    if x % 2 == 0 && y % 2 == 0 {
                        self.u[(y / 2) * self.w / 2 + x / 2] = uu;
                        self.v[(y / 2) * self.w / 2 + x / 2] = vv;
                    }
                }
            }
        }
    }
    fn write(&self, out: &mut impl Write) -> std::io::Result<()> {
        out.write_all(&self.y)?;
        out.write_all(&self.u)?;
        out.write_all(&self.v)
    }
}

// 5×7 点阵字体：数字 + A-F
const FONT: [[u8; 7]; 16] = [
    [14, 17, 19, 21, 25, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 2, 4, 8, 31],
    [31, 2, 4, 2, 1, 17, 14],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 30, 1, 1, 17, 14],
    [6, 8, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 2, 12],
    [14, 17, 17, 31, 17, 17, 17],
    [30, 17, 17, 30, 17, 17, 30],
    [14, 17, 16, 16, 16, 17, 14],
    [28, 18, 17, 17, 17, 18, 28],
    [31, 16, 16, 30, 16, 16, 31],
    [31, 16, 16, 30, 16, 16, 16],
];

fn text(f: &mut Frame, x: usize, y: usize, s: &str, px: usize) {
    let mut cx = x;
    for ch in s.chars() {
        let g = match ch {
            '0'..='9' => Some(ch as usize - '0' as usize),
            'A'..='F' => Some(10 + ch as usize - 'A' as usize),
            _ => None,
        };
        if let Some(g) = g {
            for (row, bits) in FONT[g].iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 {
                        f.rect(cx + col * px, y + row * px, cx + (col + 1) * px, y + (row + 1) * px, (255, 255, 255));
                    }
                }
            }
        }
        cx += 6 * px;
    }
}

pub const BITS: usize = 24;
/// 条码区域（相对内容宽高的比例）。
pub const CODE_X0: f32 = 0.10;
pub const CODE_X1: f32 = 0.90;
pub const CODE_Y0: f32 = 0.77;
pub const CODE_Y1: f32 = 0.83;

pub fn code_word(id: char, frame: u32) -> u32 {
    (frame & 0xFFFF) | (clip_code(id) << 16) | (0b1010 << 20)
}

pub fn render(spec: &Spec, n: u32) -> Frame {
    let (w, h) = (spec.width as usize, spec.height as usize);
    let mut f = Frame::new(w, h, spec.bg);
    let s = h / 9;
    f.rect(0, 0, s, s, (230, 30, 30));
    f.rect(w - s, 0, w, s, (30, 220, 60));
    f.rect(0, h - s, s, h, (40, 60, 240));
    f.rect(w - s, h - s, w, h, (250, 230, 40));
    f.ring(w as f32 / 2.0, h as f32 / 2.0, h as f32 * 0.18, (h as f32 / 90.0).max(4.0));
    let word = code_word(spec.id, n);
    let bw = (CODE_X1 - CODE_X0) * w as f32 / BITS as f32;
    let (y0, y1) = ((CODE_Y0 * h as f32) as usize & !1, (CODE_Y1 * h as f32) as usize & !1);
    f.rect((CODE_X0 * w as f32) as usize & !1, y0 - 4, (CODE_X1 * w as f32) as usize & !1, y1 + 4, (128, 128, 128));
    for b in 0..BITS {
        let x0 = (CODE_X0 * w as f32 + b as f32 * bw) as usize & !1;
        let x1 = (CODE_X0 * w as f32 + (b + 1) as f32 * bw) as usize & !1;
        let on = word & (1 << b) != 0;
        f.rect(x0 + 2, y0, x1.saturating_sub(2), y1, if on { (255, 255, 255) } else { (0, 0, 0) });
    }
    let px = (h / 120).max(2);
    text(&mut f, s + 8, 8, &format!("{} {:05}", spec.id.to_ascii_uppercase(), n), px);
    if n.is_multiple_of(spec.fps) {
        let (fx0, fx1) = ((w * 2 / 5) & !1, (w * 3 / 5) & !1);
        f.rect(fx0, (h * 85 / 100) & !1, fx1, (h * 95 / 100) & !1, (255, 255, 255));
    }
    f
}

/// 生成 48 kHz 双声道 PCM：每整秒 1 kHz 脉冲 30 ms，其余静音。`offset_ms` 让音频晚起。
pub fn write_wav(path: &Path, seconds: u32) -> std::io::Result<()> {
    let sr = 48000u32;
    let n = sr * seconds;
    let mut data = Vec::with_capacity(n as usize * 4);
    for i in 0..n {
        let t = i % sr;
        let v = if t < sr * 30 / 1000 { ((t as f32 / sr as f32 * 1000.0 * std::f32::consts::TAU).sin() * 16000.0) as i16 } else { 0 };
        data.extend_from_slice(&v.to_le_bytes());
        data.extend_from_slice(&v.to_le_bytes());
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data.len() as u32).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&sr.to_le_bytes())?;
    f.write_all(&(sr * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&(data.len() as u32).to_le_bytes())?;
    f.write_all(&data)
}

/// 生成一段校准片（H.264 + 可选 AAC，MP4）。
pub fn generate(ffmpeg: &Path, spec: &Spec, out: &Path) -> Result<(), String> {
    let wav = out.with_extension("pulse.wav");
    if spec.audio {
        write_wav(&wav, spec.seconds).map_err(|e| e.to_string())?;
    }
    let mut c = Command::new(ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-s"])
        .arg(format!("{}x{}", spec.width, spec.height))
        .args(["-r", &spec.fps.to_string(), "-i", "pipe:0"]);
    if spec.audio {
        c.arg("-i").arg(&wav);
    }
    c.args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "14", "-g", &spec.gop.to_string(), "-pix_fmt", "yuv420p"]);
    if spec.audio {
        c.args(["-c:a", "aac", "-b:a", "192k", "-shortest"]);
    }
    c.args(["-movflags", "+faststart"]).arg(out).stdin(Stdio::piped());
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    {
        let mut si = std::io::BufWriter::with_capacity(1 << 22, child.stdin.take().unwrap());
        for n in 0..spec.fps * spec.seconds {
            render(spec, n).write(&mut si).map_err(|e| e.to_string())?;
        }
        si.flush().map_err(|e| e.to_string())?;
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&wav);
    if !st.success() {
        return Err(format!("生成 {} 失败", spec.id));
    }
    Ok(())
}

/// 从灰度帧（宽 w、高 h）读取条码。content 为内容区域 (x0, y0, w, h)，用于等比补边时定位。
pub fn read_code(gray: &[u8], w: usize, content: (usize, usize, usize, usize)) -> Option<(char, u32)> {
    let (cx, cy, cw, ch) = content;
    let yy = cy + ((CODE_Y0 + CODE_Y1) / 2.0 * ch as f32) as usize;
    let bw = (CODE_X1 - CODE_X0) * cw as f32 / BITS as f32;
    let mut word = 0u32;
    for b in 0..BITS {
        let xx = cx + (CODE_X0 * cw as f32 + (b as f32 + 0.5) * bw) as usize;
        // 3×3 平均
        let mut s = 0u32;
        for dy in 0..3 {
            for dx in 0..3 {
                s += gray[(yy + dy - 1) * w + xx + dx - 1] as u32;
            }
        }
        if s / 9 > 128 {
            word |= 1 << b;
        }
    }
    if (word >> 20) & 0xF != 0b1010 {
        return None;
    }
    let id = ((word >> 16) & 0xF) as u8;
    Some(((b'a' + id - 1) as char, word & 0xFFFF))
}

/// 底部闪光块是否点亮。
pub fn flash_on(gray: &[u8], w: usize, content: (usize, usize, usize, usize)) -> bool {
    let (cx, cy, cw, ch) = content;
    let (x, y) = (cx + cw / 2, cy + ch * 90 / 100);
    gray[y * w + x] > 200
}

/// 圆环横纵直径（像素）：沿中心水平/垂直扫描最外侧白像素。
pub fn ring_diameters(gray: &[u8], w: usize, h: usize, content: (usize, usize, usize, usize)) -> (f32, f32) {
    let (cx, cy, cw, ch) = content;
    let (mx, my) = (cx + cw / 2, cy + ch / 2);
    let row = &gray[my * w..(my + 1) * w];
    let white = |v: u8| v > 200;
    let left = (cx..mx).find(|&x| white(row[x]));
    let right = (mx..cx + cw).rev().find(|&x| white(row[x]));
    let (ylo, yhi) = (my - ch / 4, (my + ch / 4).min(h));
    let top = (ylo..my).find(|&y| white(gray[y * w + mx]));
    let bottom = (my..yhi).rev().find(|&y| white(gray[y * w + mx]));
    match (left, right, top, bottom) {
        (Some(l), Some(r), Some(t), Some(b)) => ((r - l) as f32, (b - t) as f32),
        _ => (0.0, 0.0),
    }
}
