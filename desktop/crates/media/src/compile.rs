//! PlanCompiler：RenderPlan → ffmpeg 参数。生产导出、接缝预览和自动测试共用这一份实现。
//!
//! 每段一个输入（-ss 精确定位 + -t 限读），视频：fps 对齐 → 画幅（scale/setsar/crop/pad）→
//! 补末帧并裁到分配的帧数；音频：保留相对视频的偏移（晚起补前静音）→ 48k 双声道 → 补尾静音并裁到分配的采样数；
//! 无音轨生成等长静音。视频与音频分别串接，再按帧号/采样号重建连续时间轴。

use crate::encoders::Encoder;
use std::path::Path;
use vm_core::plan::{PlanSegment, RenderPlan};
use vm_core::{Fit, Rational};

fn fps_str(r: Rational) -> String {
    format!("{}/{}", r.num, r.den)
}

fn video_chain(i: usize, s: &PlanSegment, plan: &RenderPlan, hw_nv12: bool) -> String {
    let l = &s.layout;
    let mut f = format!("[{i}:{}]", s.video_stream);
    f += &format!("fps={}:start_time=0,", fps_str(plan.fps));
    f += &format!("scale={}:{}:flags=bicubic,setsar=1", l.scale_w, l.scale_h);
    match l.fit {
        Fit::Stretch => {}
        Fit::Contain => {
            if l.pad_x > 0 || l.pad_y > 0 {
                f += &format!(",pad={}:{}:{}:{}:black", plan.width, plan.height, l.pad_x, l.pad_y);
            }
        }
        Fit::Cover => {
            f += &format!(",crop={}:{}:{}:{}", plan.width, plan.height, l.crop_x, l.crop_y);
        }
    }
    f += &format!(",format={}", if hw_nv12 { "nv12" } else { "yuv420p" });
    f += &format!(",tpad=stop=-1:stop_mode=clone,trim=end_frame={},setpts=PTS-STARTPTS[v{i}]", s.frames);
    f
}

fn audio_chain(i: usize, s: &PlanSegment, plan: &RenderPlan) -> String {
    let sr = plan.sample_rate;
    let layout = if plan.channels == 1 { "mono" } else { "stereo" };
    match s.audio_stream {
        Some(a) => format!(
            "[{i}:{a}]aresample={sr}:async=1:first_pts=0,aformat=sample_fmts=fltp:sample_rates={sr}:channel_layouts={layout},\
             apad,atrim=end_sample={n},asetpts=PTS-STARTPTS[a{i}]",
            n = s.samples
        ),
        None => format!(
            "anullsrc=r={sr}:cl={layout},atrim=end_sample={n},asetpts=PTS-STARTPTS[a{i}]",
            n = s.samples
        ),
    }
}

/// 生成完整的 filter_complex。
pub fn filter_graph(plan: &RenderPlan, hw_nv12: bool) -> String {
    let n = plan.segments.len();
    let mut parts = Vec::new();
    for (i, s) in plan.segments.iter().enumerate() {
        parts.push(video_chain(i, s, plan, hw_nv12));
        parts.push(audio_chain(i, s, plan));
    }
    let vins: String = (0..n).map(|i| format!("[v{i}]")).collect();
    let ains: String = (0..n).map(|i| format!("[a{i}]")).collect();
    parts.push(format!("{vins}concat=n={n}:v=1:a=0,setpts=N/({})/TB[vout]", fps_str(plan.fps)));
    parts.push(format!("{ains}concat=n={n}:v=0:a=1,asetpts=N/{}/TB[aout]", plan.sample_rate));
    parts.join(";")
}

/// 输入参数：每段 -ss 精确入点（微秒向下取整）与 -t 限读。
pub fn input_args(plan: &RenderPlan) -> Vec<String> {
    let mut a = Vec::new();
    for s in &plan.segments {
        let read = s.duration.add(Rational::int(1)).unwrap_or(s.duration);
        a.push("-ss".into());
        a.push(s.in_sec.to_seconds_floor_us());
        a.push("-t".into());
        a.push(read.to_seconds_floor_us());
        a.push("-i".into());
        a.push(s.path.clone());
    }
    a
}

/// 完整导出参数（不含程序名）。输出写到 tmp_out，进度走 stdout。
pub fn export_args(plan: &RenderPlan, enc: &Encoder, tmp_out: &Path) -> Vec<String> {
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into(), "-loglevel".into(), "error".into()];
    a.extend(["-progress".into(), "pipe:1".into(), "-nostats".into()]);
    a.extend(input_args(plan));
    a.push("-filter_complex".into());
    a.push(filter_graph(plan, enc.wants_nv12()));
    a.extend(["-map".into(), "[vout]".into(), "-map".into(), "[aout]".into()]);
    a.extend(enc.args(plan.width, plan.height, plan.fps));
    a.extend(["-fps_mode".into(), "passthrough".into()]);
    a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
    a.extend(["-ar".into(), plan.sample_rate.to_string(), "-ac".into(), plan.channels.to_string()]);
    a.extend(["-map_metadata".into(), "-1".into(), "-map_chapters".into(), "-1".into()]);
    a.extend(["-movflags".into(), "+faststart".into(), "-f".into(), "mp4".into()]);
    a.push(tmp_out.display().to_string());
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use vm_core::ProjectV1;
    const SAMPLE: &str = include_str!("../../../tests/fixtures/valmoments/three-clips.vmproj.json");
    #[test]
    fn graph_shape() {
        let p = ProjectV1::from_json(SAMPLE).unwrap();
        let plan = RenderPlan::compile(&p).unwrap();
        let g = filter_graph(&plan, false);
        assert!(g.contains("[0:0]fps=60/1:start_time=0,scale=1280:720"));
        assert!(g.contains("trim=end_frame=600"));
        assert!(g.contains("trim=end_frame=540"));
        assert!(g.contains("anullsrc=r=48000:cl=stereo,atrim=end_sample=528000"));
        assert!(g.contains("concat=n=3:v=1:a=0"));
        let ia = input_args(&plan);
        assert_eq!(&ia[..6], &["-ss", "8.000000", "-t", "11.000000", "-i", "media/a.mp4"]);
    }
}
