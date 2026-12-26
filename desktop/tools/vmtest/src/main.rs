//! vmtest：独立复测工具。
//!   vmtest gen <目录>                      生成 a/b/c 校准片
//!   vmtest media <工作目录> <结果目录>      Media 组（MED-01～06），退出码 0/1/2
mod calib;
mod media;
mod report;

use std::path::PathBuf;

fn env_json(tools: &vm_media::MediaTools) -> serde_json::Value {
    serde_json::json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "ffmpeg": tools.version(),
        "vmtest": env!("CARGO_PKG_VERSION"),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("");
    let code = match cmd {
        "gen" => {
            let dir = PathBuf::from(&args[2]);
            std::fs::create_dir_all(&dir).unwrap();
            let tools = vm_media::MediaTools::locate().expect("ffmpeg");
            for s in media::specs() {
                let t = std::time::Instant::now();
                calib::generate(&tools.ffmpeg, &s, &dir.join(format!("{}.mp4", s.id))).unwrap();
                println!("生成 {}.mp4 {:.1}s", s.id, t.elapsed().as_secs_f32());
            }
            0
        }
        "media" => {
            let work = PathBuf::from(&args[2]);
            let res = PathBuf::from(&args[3]);
            let tools = match vm_media::MediaTools::locate() {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("缺少媒体工具：{e}");
                    std::process::exit(2);
                }
            };
            let dir = work.join("校准 素材");
            let out = work.join("导出 成片");
            let _ = std::fs::remove_dir_all(&out);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::create_dir_all(&out).unwrap();
            for s in media::specs() {
                let p = dir.join(format!("{}.mp4", s.id));
                if !p.exists() {
                    let t = std::time::Instant::now();
                    calib::generate(&tools.ffmpeg, &s, &p).unwrap();
                    println!("生成 {}.mp4 {:.1}s", s.id, t.elapsed().as_secs_f32());
                }
            }
            let rep_enc = vm_media::encoders::probe_encoders(&tools, &out);
            let encoder = match std::env::var("VM_TEST_ENCODER")
                .ok()
                .and_then(|n| vm_media::encoders::ALL.into_iter().find(|e| e.ffmpeg_name() == n))
            {
                Some(e) => e,
                None => rep_enc.best(false).expect("没有可用编码器"),
            };
            println!("编码器：{}", encoder.ffmpeg_name());
            let ctx = media::Ctx { tools, dir, out, encoder };
            let mut rep = report::Report::default();
            let t = std::time::Instant::now();
            if let Err(e) = media::run(&ctx, &mut rep) {
                rep.check("MEDIA.run", false, "完整执行", e, "");
            }
            let mut env = env_json(&ctx.tools);
            env["encoder"] = ctx.encoder.ffmpeg_name().into();
            env["encoders"] = serde_json::to_value(&rep_enc).unwrap();
            env["seconds"] = t.elapsed().as_secs().into();
            rep.write(&res, "media", env).unwrap();
            println!(
                "Media: {} 通过 / {} 失败 / {} 缺测",
                rep.cases.len() - rep.failed() - rep.blocked_count(),
                rep.failed(),
                rep.blocked_count()
            );
            rep.exit_code()
        }
        _ => {
            eprintln!("用法：vmtest gen <目录> | vmtest media <工作目录> <结果目录>");
            2
        }
    };
    std::process::exit(code);
}
