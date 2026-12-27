//! PLAY-01 诊断与 PERF-02/03 的判定。输入是应用写出的 bench-play.json 与外部采样器的进程组样本，
//! 输出逐项 case。规则写死在这里并有单元测试：样本、切片、取消终态或采样窗口缺任何一项都不得判通过，
//! 分母取配置值（10 段 × 5 轮、3 轮 × 100 次、3 轮 × 5 次），不随实际数据缩小。

use crate::report::Report;
use serde_json::{json, Value};

pub const ROUNDS: usize = 3;
pub const SWITCHES_PER_ROUND: usize = 100;
pub const CANCELS_PER_ROUND: usize = 5;
/// 每个 60 秒采样窗口至少要有的样本数（1 Hz，允许个别采样延迟）
pub const MIN_WINDOW_SAMPLES: usize = 50;

#[derive(Clone, Copy)]
pub struct Sample {
    pub t: i64,
    pub ws: f64,
    pub cpu: Option<f64>,
}

pub fn parse_samples(v: &Value) -> Vec<Sample> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| Some(Sample { t: x["t"].as_i64()?, ws: x["ws"].as_f64().unwrap_or(0.0), cpu: x["cpu_seconds"].as_f64() }))
        .collect()
}

fn pct(v: &[f64], p: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[((p * s.len() as f64).ceil() as usize).max(1) - 1]
}

/// 窗口内样本：均值 MiB、CPU%（按逻辑处理器归一）、样本数
fn window(samples: &[Sample], a: i64, b: i64, lp: f64) -> (usize, f64, Option<f64>) {
    let w: Vec<&Sample> = samples.iter().filter(|s| s.t >= a && s.t <= b).collect();
    if w.is_empty() {
        return (0, 0.0, None);
    }
    let mean = w.iter().map(|s| s.ws).sum::<f64>() / w.len() as f64 / 1048576.0;
    let cpu = match (w.first().and_then(|s| s.cpu), w.last().and_then(|s| s.cpu)) {
        (Some(c0), Some(c1)) if w.len() > 1 => {
            let secs = (w.last().unwrap().t - w.first().unwrap().t) as f64 / 1000.0;
            Some(100.0 * (c1 - c0) / secs.max(1.0) / lp.max(1.0))
        }
        _ => None,
    };
    (w.len(), mean, cpu)
}

/// `residue`：退出 10 秒后遗留的本应用进程数（None = 未检查）。
pub fn analyze(play: &Value, samples: &[Sample], lp: f64, residue: Option<i64>, rep: &mut Report) {
    let ev = "play01-diag.json";
    // ---------------- PLAY-01 诊断
    let rounds = play["config"]["rounds"].as_u64().unwrap_or(5) as usize;
    let clips = play["config"]["clips"].as_u64().unwrap_or(10) as usize;
    let planned = rounds * clips;
    let list = play["samples"].as_array().cloned().unwrap_or_default();
    let correct: Vec<&Value> = list.iter().filter(|s| s["correct"].as_bool() == Some(true)).collect();
    let timed: Vec<f64> = correct.iter().filter_map(|s| s["ms"].as_f64()).filter(|ms| *ms < 5000.0).collect();
    let timeouts = list.len() - timed.len().min(list.len());
    let complete = list.len() == planned && correct.len() == planned && timed.len() == planned && planned == 50;
    let (p50, p95) = if timed.is_empty() { (f64::NAN, f64::NAN) } else { (pct(&timed, 0.5), pct(&timed, 0.95)) };
    rep.check_kind(
        "PLAY-01.diag",
        complete && p50 <= 300.0 && p95 <= 750.0,
        "诊断：固定 10 段 × 5 轮 = 50 次，全部正确画面且 5 秒内；帧回调 P50≤300 ms、P95≤750 ms",
        format!(
            "计划 {planned}（配置 {clips} 段 × {rounds} 轮，实际找到 {} 段），测得 {}，正确 {}，超时/无帧 {timeouts}，P50 {:.1} ms，P95 {:.1} ms",
            play["found_clips"].as_u64().unwrap_or(0),
            list.len(),
            correct.len(),
            p50,
            p95
        ),
        ev,
        "diagnostic",
    );

    // ---------------- PERF-02
    let Some(p2) = play.get("perf02").filter(|v| v.is_object()) else {
        rep.check_kind("PERF-02.ci", false, "PERF-02 有完整记录", "bench-play.json 中没有 perf02", ev, "automated-ci");
        rep.check_kind("PERF-03.ci", false, "PERF-03 有完整记录", "bench-play.json 中没有 perf02", ev, "automated-ci");
        return;
    };
    let mark = |n: &str| p2["marks"].as_array().into_iter().flatten().find(|m| m["name"] == n).and_then(|m| m["t"].as_i64());
    let sw = p2["switches"].as_array().cloned().unwrap_or_default();
    let cc = p2["cancels"].as_array().cloned().unwrap_or_default();
    let mut problems: Vec<String> = Vec::new();
    for r in 1..=ROUNDS {
        let rs: Vec<&Value> = sw.iter().filter(|s| s["round"].as_u64() == Some(r as u64)).collect();
        let bad = rs.iter().filter(|s| s["ok"].as_bool() != Some(true)).count();
        if rs.len() != SWITCHES_PER_ROUND || bad > 0 {
            problems.push(format!("第 {r} 轮切片 {}/{SWITCHES_PER_ROUND}，错片 {bad}", rs.len()));
        }
        let rc: Vec<&Value> = cc.iter().filter(|c| c["round"].as_u64() == Some(r as u64)).collect();
        let good = rc.iter().filter(|c| c["started"].as_bool() == Some(true) && c["terminal"] == "cancelled").count();
        if rc.len() != CANCELS_PER_ROUND || good != CANCELS_PER_ROUND {
            problems.push(format!("第 {r} 轮取消 {}/{CANCELS_PER_ROUND}，编码已开始且终态为已取消的 {good}", rc.len()));
        }
    }
    let errs = p2["errors"].as_array().map_or(0, |a| a.len());
    if errs > 0 {
        problems.push(format!("记录到 {errs} 个错误"));
    }
    let mut win = |name: &str, a: &str, b: &str| -> Option<(f64, Option<f64>)> {
        match (mark(a), mark(b)) {
            (Some(x), Some(y)) => {
                let (n, mean, cpu) = window(samples, x, y, lp);
                if n < MIN_WINDOW_SAMPLES {
                    problems.push(format!("{name} 采样窗口只有 {n} 个样本（至少 {MIN_WINDOW_SAMPLES}）"));
                    None
                } else {
                    Some((mean, cpu))
                }
            }
            _ => {
                problems.push(format!("缺少 {name} 的阶段时刻"));
                None
            }
        }
    };
    let base = win("基线", "baseline_start", "baseline_end");
    let rec: Vec<Option<(f64, Option<f64>)>> = (1..=ROUNDS)
        .map(|r| win(&format!("第 {r} 轮恢复"), &format!("round{r}_recovery_start"), &format!("round{r}_recovery_end")))
        .collect();
    let peaks: Vec<f64> = (1..=ROUNDS)
        .map(|r| match (mark(&format!("round{r}_start")), mark(&format!("round{r}_end"))) {
            (Some(a), Some(b)) => samples.iter().filter(|s| s.t >= a && s.t <= b).map(|s| s.ws / 1048576.0).fold(0.0, f64::max),
            _ => 0.0,
        })
        .collect();
    for (i, r) in rec.iter().enumerate() {
        if let Some((m, cpu)) = r {
            if *m > 300.0 {
                problems.push(format!("第 {} 轮恢复内存 {m:.1} MiB > 300", i + 1));
            }
            match cpu {
                Some(c) if *c >= 1.0 => problems.push(format!("第 {} 轮恢复 CPU {c:.3}% ≥ 1%", i + 1)),
                None => problems.push(format!("第 {} 轮恢复没有 CPU 样本", i + 1)),
                _ => {}
            }
        }
    }
    let fmt_rec = |r: &Option<(f64, Option<f64>)>| {
        r.map_or("缺".into(), |(m, c)| format!("{m:.1} MiB/{}", c.map_or("缺".into(), |c| format!("{c:.3}%"))))
    };
    rep.check_kind(
        "PERF-02.ci",
        problems.is_empty(),
        "三轮 × 100 次切片全部正确 + 每轮 5 次编码开始后取消且终态为已取消；基线与每轮恢复各采满 60 秒；恢复内存 ≤300 MiB、CPU <1%",
        format!(
            "基线 {}；峰值 {}；恢复 {}；切片 {} 条；取消 {} 条；{}",
            base.map_or("缺".into(), |b| format!("{:.1} MiB", b.0)),
            peaks.iter().map(|p| format!("{p:.1}")).collect::<Vec<_>>().join("/"),
            rec.iter().map(fmt_rec).collect::<Vec<_>>().join("，"),
            sw.len(),
            cc.len(),
            if problems.is_empty() { "无问题".to_string() } else { problems.join("；") }
        ),
        "perf02-memory.json",
        "automated-ci",
    );
    // ---------------- PERF-03：不逐轮增长超阈值，退出无残留
    let mut p3 = Vec::new();
    let (b0, r) = (base.map(|b| b.0), rec.iter().map(|r| r.map(|x| x.0)).collect::<Vec<_>>());
    let growth = match (b0, r[0], r[1], r[2]) {
        (Some(b), Some(a1), Some(a2), Some(a3)) => {
            let growing = a1 < a2 && a2 < a3;
            let over = (a3 - b) > 32.0 || (b > 0.0 && (a3 - b) / b > 0.15);
            if growing && over {
                p3.push(format!("恢复均值逐轮增长且末轮较基线 +{:.1} MiB", a3 - b));
            }
            format!("末轮较基线 {:+.1} MiB，逐轮增长={growing}", a3 - b)
        }
        _ => {
            p3.push("恢复或基线数据不全，不能判定".into());
            "数据不全".into()
        }
    };
    match residue {
        Some(0) => {}
        Some(n) => p3.push(format!("退出后遗留 {n} 个进程")),
        None => p3.push("没有退出残留检查".into()),
    }
    rep.check_kind(
        "PERF-03.ci",
        p3.is_empty(),
        "恢复均值不逐轮增长超过 32 MiB 或 15%；退出 10 秒后无本应用遗留进程",
        format!(
            "{growth}；残留 {}；{}",
            residue.map_or("未查".into(), |n| n.to_string()),
            if p3.is_empty() { "无问题".into() } else { p3.join("；") }
        ),
        "perf02-memory.json",
        "automated-ci",
    );
}

/// 生成一份「各项都合格」的合成输入，供判定逻辑与 CI 失败注入自检使用（不是性能证据）。
pub fn good_fixture() -> (Value, Value) {
    let samples_play: Vec<Value> = (0..50)
        .map(|i| json!({"round": i / 10, "clip": format!("bench-{}.mp4", (b'd' + (i % 10) as u8) as char), "expect": ((b'd' + (i % 10) as u8) as char).to_string(),
            "ms": 40.0 + (i % 7) as f64, "correct": true, "code": {"id": ((b'd' + (i % 10) as u8) as char).to_string(), "frame": 0}}))
        .collect();
    let t0: i64 = 1_700_000_000_000;
    let mut marks = vec![];
    let mut t = t0 + 60_000;
    marks.push(json!({"name": "baseline_start", "t": t}));
    t += 60_000;
    marks.push(json!({"name": "baseline_end", "t": t}));
    let mut switches = vec![];
    let mut cancels = vec![];
    for r in 1..=ROUNDS {
        marks.push(json!({"name": format!("round{r}_start"), "t": t}));
        t += 90_000;
        marks.push(json!({"name": format!("round{r}_end"), "t": t}));
        t += 60_000;
        marks.push(json!({"name": format!("round{r}_recovery_start"), "t": t}));
        t += 60_000;
        marks.push(json!({"name": format!("round{r}_recovery_end"), "t": t}));
        for i in 0..SWITCHES_PER_ROUND {
            switches.push(json!({"round": r, "i": i, "expect": "d", "got": "d", "ok": true, "ms": 50.0}));
        }
        for k in 0..CANCELS_PER_ROUND {
            cancels.push(json!({"round": r, "k": k, "job_id": format!("j{r}{k}"), "started": true, "progress_at_cancel": 0.1, "terminal": "cancelled", "error": null}));
        }
    }
    let play = json!({"config": {"rounds": 5, "clips": 10}, "found_clips": 10, "planned": 50, "samples": samples_play,
        "perf02": {"marks": marks, "errors": [], "switches": switches, "cancels": cancels}});
    let end = t + 5_000;
    let mem: Vec<Value> = (0..=((end - t0) / 1000))
        .map(|k| json!({"t": t0 + k * 1000, "ws": 70.0 * 1048576.0, "cpu_seconds": k as f64 * 0.002, "procs": 7}))
        .collect();
    (play, Value::Array(mem))
}

/// 失败注入：在合格输入上制造单一缺陷。
pub fn inject(kind: &str, play: &mut Value, mem: &mut Value) -> bool {
    match kind {
        "zero_videos" => {
            play["found_clips"] = json!(0);
            play["samples"] = json!([]);
        }
        "missing_sample" => {
            play["samples"].as_array_mut().unwrap().pop();
        }
        "missing_cancel" => {
            let c = play["perf02"]["cancels"].as_array_mut().unwrap();
            let last = c.last_mut().unwrap();
            last["terminal"] = Value::Null;
        }
        "missing_switch" => {
            play["perf02"]["switches"].as_array_mut().unwrap().remove(150);
        }
        "missing_mem_window" => {
            let marks = play["perf02"]["marks"].as_array().unwrap().clone();
            let t = |n: &str| marks.iter().find(|m| m["name"] == n).unwrap()["t"].as_i64().unwrap();
            let (a, b) = (t("round2_recovery_start"), t("round2_recovery_end"));
            let keep: Vec<Value> = mem
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| {
                    let x = s["t"].as_i64().unwrap();
                    x < a || x > b
                })
                .cloned()
                .collect();
            *mem = Value::Array(keep);
        }
        "wrong_frame" => {
            play["samples"][7]["correct"] = json!(false);
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(play: &Value, mem: &Value, residue: Option<i64>) -> Vec<(String, String)> {
        let mut rep = Report::default();
        analyze(play, &parse_samples(mem), 4.0, residue, &mut rep);
        rep.cases.into_iter().map(|c| (c.id, c.status)).collect()
    }

    #[test]
    fn good_fixture_passes() {
        let (p, m) = good_fixture();
        let r = run(&p, &m, Some(0));
        assert!(r.iter().all(|(_, s)| s == "PASS"), "{r:?}");
        assert_eq!(r.len(), 3);
    }

    #[test]
    fn every_injection_blocks_release() {
        for k in ["zero_videos", "missing_sample", "missing_cancel", "missing_switch", "missing_mem_window", "wrong_frame"] {
            let (mut p, mut m) = good_fixture();
            assert!(inject(k, &mut p, &mut m));
            let r = run(&p, &m, Some(0));
            assert!(r.iter().any(|(_, s)| s == "FAIL"), "注入 {k} 后仍全部通过：{r:?}");
        }
        // 没有退出残留检查、或有残留 → PERF-03 不通过
        let (p, m) = good_fixture();
        assert!(run(&p, &m, None).iter().any(|(id, s)| id == "PERF-03.ci" && s == "FAIL"));
        assert!(run(&p, &m, Some(2)).iter().any(|(id, s)| id == "PERF-03.ci" && s == "FAIL"));
        // 旧格式（无逐次记录）不得通过
        let (mut p, m) = good_fixture();
        p["perf02"].as_object_mut().unwrap().remove("switches");
        assert!(run(&p, &m, Some(0)).iter().any(|(id, s)| id == "PERF-02.ci" && s == "FAIL"));
    }
}
