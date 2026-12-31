//! vmtest：独立复测工具。
//!   vmtest gen <目录>                      生成 a/b/c 校准片
//!   vmtest media <工作目录> <结果目录>      Media 组（MED-01～06），退出码 0/1/2
//!   vmtest analyze-bench <bench-play.json> <进程组样本.json> <结果目录> [残留进程数|-] [逻辑处理器数]
//!                                          PLAY-01 诊断 / PERF-02 / PERF-03 判定，退出码 0/1
//!   vmtest bench-fixture <目录> [注入类型]   生成判定自检用的合成输入（可注入单一缺陷）
//!   vmtest livematch-watch <测试资料目录> <结果目录> [分钟]   MATCH-02 真机新录像取证
//!   vmtest livematch-recheck <测试资料目录> <结果目录>        MATCH-03 重启/重复同步/断开恢复复核
mod bench;
mod calib;
mod livematch;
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
        "gen10" => {
            // PLAY-01 用：10 段内容不同的 1080p60 H.264（短/长关键帧间距各半），片号 d..m
            let dir = PathBuf::from(&args[2]);
            std::fs::create_dir_all(&dir).unwrap();
            let tools = vm_media::MediaTools::locate().expect("ffmpeg");
            for (i, id) in "defghijklm".chars().enumerate() {
                let s = calib::Spec {
                    id,
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    seconds: 10,
                    bg: ((40 + i * 20) as u8, (120 - i * 9) as u8, (60 + i * 15) as u8),
                    audio: true,
                    gop: if i % 2 == 0 { 30 } else { 300 },
                };
                let p = dir.join(format!("bench-{id}.mp4"));
                if !p.exists() {
                    calib::generate(&tools.ffmpeg, &s, &p).unwrap();
                }
                println!("{}", p.display());
            }
            0
        }
        "search10k" => {
            // 查询基准：1 万条合成记录（只测检索，不含界面渲染），50 次不同查询
            let out = PathBuf::from(&args[2]);
            let agents = ["芮娜", "捷风", "霓虹", "贤者", "猎枭", "幽影", "雷兹", "零"];
            let maps = ["天枢云网", "森寒冬港", "日落之城", "幽邃地窟", "隐世修所", "亚海悬城"];
            let make = |count: usize| -> Vec<vm_library::search::ClipSummary> {
                (0..count)
                    .map(|i| vm_library::search::ClipSummary {
                        id: format!("c{i:05}"),
                        file_name: format!("{}_{}.mp4", if i % 97 == 0 { "space" } else { "clip" }, i),
                        path: String::new(),
                        status: "ok".into(),
                        kind: "game".into(),
                        duration_ms: Some(20_000 + (i as i64 % 40) * 1000),
                        size: 10_000_000 + i as i64,
                        width: Some(if i % 50 == 0 { 3840 } else { 1440 }),
                        height: Some(if i % 50 == 0 { 2160 } else { 1080 }),
                        time_ms: Some(1_700_000_000_000 + i as i64 * 600_000),
                        kills: [0, 3, 3, 4, 5, 0, 3][i % 7],
                        kills_manual: false,
                        type_name: Some(["击杀集锦", "三杀时刻", "三杀时刻", "四杀时刻", "五杀时刻", "死亡集锦", "三杀时刻"][i % 7].into()),
                        agent: Some(agents[i % agents.len()].into()),
                        map: Some(maps[i % maps.len()].into()),
                        mode: Some("竞技模式".into()),
                        score: None,
                        kda: None,
                        won: if i % 3 == 0 { None } else { Some(i % 3 == 1) },
                        favorite: i % 11 == 0,
                        tags: if i % 13 == 0 { vec!["待剪".into()] } else { vec![] },
                        note: None,
                        account_id: Some("u1".into()),
                        account_alias: Some("演示".into()),
                        match_key: Some(format!("u1/m{}", i / 3)),
                        media_version: 1,
                        anchor_ms: None,
                    })
                    .collect()
            };
            // W6：查询序列（词 + 排序）、索引规模、每次上限都取自合法场景清单 bench-scenario.json（台账按同一份逐项核对）
            let sc = &bench::scenario()["search"];
            let seq: Vec<String> = sc["query_sequence"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
            let limit = sc["limit"].as_u64().unwrap() as usize;
            // 同一组 50 次查询（固定顺序）分别在 1,000 与 10,000 条合成索引上各跑一遍；逐次原始耗时全部保存
            let run = |idx: &Vec<vm_library::search::ClipSummary>| -> Vec<f64> {
                let mut ms = Vec::new();
                for item in &seq {
                    let (text, sort) = item.rsplit_once('|').expect("查询序列项应为「词|排序」");
                    let q = vm_library::search::Query { text: text.into(), sort: Some(sort.into()), limit, ..Default::default() };
                    let t = std::time::Instant::now();
                    let r = vm_library::search::search(idx, 1, &q, &[]);
                    ms.push(t.elapsed().as_secs_f64() * 1000.0);
                    assert!(r.items.len() <= limit);
                }
                ms
            };
            let stats = |ms: &Vec<f64>| -> (f64, f64) {
                let mut s = ms.clone();
                s.sort_by(|a, b| a.partial_cmp(b).unwrap());
                (s[(s.len() as f64 * 0.5).ceil() as usize - 1], s[(s.len() as f64 * 0.95).ceil() as usize - 1])
            };
            let (n1k, n10k) = (sc["index_sizes"]["1k"].as_u64().unwrap() as usize, sc["index_sizes"]["10k"].as_u64().unwrap() as usize);
            let small = make(n1k);
            let ms1k = run(&small);
            let idx = make(n10k);
            let ms = run(&idx);
            let (p50, p95) = stats(&ms);
            let (p50k, p95k) = stats(&ms1k);
            let v = serde_json::json!({"protocol": bench::protocol(), "n": n10k, "queries": seq.len(), "p50_ms": p50, "p95_ms": p95, "samples_ms": ms,
                "n1000": {"n": n1k, "queries": seq.len(), "p50_ms": p50k, "p95_ms": p95k, "samples_ms": ms1k},
                "query_sequence": seq,
                "note": "Rust 检索耗时（release），不含 IPC 与界面渲染；数据由固定规则生成（无随机数），两组用同一查询序列"});
            std::fs::create_dir_all(&out).unwrap();
            std::fs::write(out.join("search10k.json"), serde_json::to_string_pretty(&v).unwrap()).unwrap();
            println!("search10k P50 {p50:.2} ms P95 {p95:.2} ms");
            if p95 <= sc["p95_max_ms"].as_f64().unwrap() {
                0
            } else {
                1
            }
        }
        "analyze-bench" => {
            let read = |p: &str| -> Option<serde_json::Value> { serde_json::from_slice(&std::fs::read(p).ok()?).ok() };
            let out = PathBuf::from(&args[4]);
            let mut rep = report::Report::default();
            match (read(&args[2]), read(&args[3])) {
                (Some(play), Some(mem)) => {
                    let residue = args.get(5).and_then(|x| x.parse::<i64>().ok());
                    let lp = args.get(6).and_then(|x| x.parse::<f64>().ok()).unwrap_or(1.0);
                    bench::analyze(&play, &bench::parse_samples(&mem), lp, residue, &mut rep);
                }
                (p, m) => {
                    let why = format!("输入缺失：bench-play={} 样本={}", p.is_some(), m.is_some());
                    for id in ["PLAY-01.diag", "PERF-02.ci", "PERF-03.ci"] {
                        rep.check_kind(id, false, "有完整输入", why.clone(), "", "automated-ci");
                    }
                }
            }
            rep.write(&out, "bench", serde_json::json!({"tool": "vmtest analyze-bench"})).unwrap();
            rep.exit_code()
        }
        "livematch-watch" | "livematch-recheck" => {
            let prof = livematch::profile_arg(&args[2]);
            let out = PathBuf::from(&args[3]);
            let mut rep = report::Report::default();
            if cmd == "livematch-watch" {
                let mins = args.get(4).and_then(|x| x.parse().ok()).unwrap_or(30);
                livematch::watch(&prof, &out, mins, &mut rep);
            } else {
                livematch::recheck(&prof, &out, &mut rep);
            }
            rep.write(&out, if cmd == "livematch-watch" { "livematch" } else { "livematch-recheck" }, serde_json::json!({})).unwrap();
            if rep.failed() > 0 {
                1
            } else if rep.cases.iter().any(|c| c.status != "PASS") {
                2
            } else {
                0
            }
        }
        "bench-fixture" => {
            let dir = PathBuf::from(&args[2]);
            std::fs::create_dir_all(&dir).unwrap();
            let (mut play, mut mem) = bench::good_fixture();
            if let Some(k) = args.get(3) {
                if !bench::inject(k, &mut play, &mut mem) {
                    eprintln!("未知注入类型：{k}");
                    std::process::exit(2);
                }
            }
            std::fs::write(dir.join("bench-play.json"), serde_json::to_string_pretty(&play).unwrap()).unwrap();
            std::fs::write(dir.join("perf-samples.json"), serde_json::to_string(&mem).unwrap()).unwrap();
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
                None => match rep_enc.best(false) {
                    Some(e) => e,
                    None => {
                        for r in &rep_enc.results {
                            eprintln!("编码器 {} 可用={} 解码={} 错误={}", r.encoder.ffmpeg_name(), r.available, r.decoded_ok, r.error);
                        }
                        let mut rep = report::Report::default();
                        rep.check(
                            "VM-22.encoder_probe_ran",
                            false,
                            "至少一个编码器可用",
                            format!("{:?}", rep_enc.results.iter().map(|r| (r.encoder.ffmpeg_name(), r.error.clone())).collect::<Vec<_>>()),
                            "",
                        );
                        rep.write(&res, "media", env_json(&tools)).unwrap();
                        std::process::exit(1);
                    }
                },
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
            env["export_timings"] = serde_json::to_value(
                media::TIMINGS
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(n, ms, d)| serde_json::json!({"name": n, "millis": ms, "duration_sec": d}))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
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
