//! PLAY-01 诊断与 PERF-02/03 的判定。输入是应用写出的 bench-play.json 与外部采样器的进程组样本，
//! 输出逐项 case。规则写死在这里并有单元测试：样本、切片、取消终态或采样窗口缺任何一项都不得判通过，
//! 分母取配置值（10 段 × 5 轮、3 轮 × 100 次、3 轮 × 5 次），不随实际数据缩小。

use crate::report::Report;
use serde_json::{json, Value};
use std::sync::OnceLock;

/// 第七轮 W6：合法场景清单（与被测数据分开）。素材与每轮顺序、切换轮转表、首帧期望、取消实例数、查询序列与索引规模、阈值都从这里读，
/// 台账侧 bench_protocol.py 读同一份文件；样本自报的期望（expect_frame、config.target_frame）只拿来对照，不当期望。
pub const SCENARIO_JSON: &str = include_str!("../../../../docs/rewrite/tools/bench-scenario.json");
/// 双端共用测试向量（Rust 单元测试与 bench_crosscheck.py 都按它核对拒绝的用例与原因）
#[cfg_attr(not(test), allow(dead_code))]
pub const VECTORS_JSON: &str = include_str!("../../../../docs/rewrite/tools/bench-vectors.json");

pub fn scenario() -> &'static Value {
    static S: OnceLock<Value> = OnceLock::new();
    S.get_or_init(|| serde_json::from_str(SCENARIO_JSON).expect("bench-scenario.json 无法解析"))
}

fn scen_f64(path: &[&str]) -> f64 {
    path.iter().fold(scenario(), |v, k| &v[*k]).as_f64().expect("bench-scenario.json 缺数值")
}

fn scen_strs(path: &[&str]) -> Vec<String> {
    path.iter()
        .fold(scenario(), |v, k| &v[*k])
        .as_array()
        .expect("bench-scenario.json 缺列表")
        .iter()
        .map(|x| x.as_str().expect("bench-scenario.json 列表项不是字符串").to_string())
        .collect()
}

pub fn protocol() -> &'static str {
    scenario()["protocol"].as_str().expect("bench-scenario.json 缺 protocol")
}

pub const ROUNDS: usize = 3;
pub const SWITCHES_PER_ROUND: usize = 100;
pub const CANCELS_PER_ROUND: usize = 5;
/// 每个 60 秒采样窗口至少要有的样本数（1 Hz，允许个别采样延迟）
pub const MIN_WINDOW_SAMPLES: usize = 50;

#[derive(Clone, Copy)]
pub struct Sample {
    pub t: i64,
    /// 缺 ws 的样本保留为 None（不当 0，否则会低估内存）
    pub ws: Option<f64>,
    pub cpu: Option<f64>,
}

/// 采样窗口的最低要求：样本数、覆盖时长（首末样本间隔）与最大断档
pub const MIN_WINDOW_SPAN_MS: i64 = 55_000;
pub const MAX_GAP_MS: i64 = 2_500;
/// 1 Hz 采样协议（第六轮 V4）：窗口首个样本距开始、末个样本距结束、相邻样本间隔都不超过 2.5 秒
pub const EDGE_MS: i64 = 2_500;

/// 窗口覆盖：时刻唯一、首尾贴近边界、无大空洞、每个样本都有内存值。压力窗时长可变，不写死。
fn coverage(samples: &[Sample], a: i64, b: i64) -> Result<usize, String> {
    if b <= a {
        return Err(format!("窗口结束不晚于开始（{a} → {b}）"));
    }
    let w: Vec<&Sample> = samples.iter().filter(|s| s.t >= a && s.t <= b).collect();
    if w.is_empty() {
        return Err("窗口内没有样本".into());
    }
    let distinct: std::collections::BTreeSet<i64> = w.iter().map(|s| s.t).collect();
    if distinct.len() != w.len() {
        return Err(format!("{} 个样本时刻重复", w.len() - distinct.len()));
    }
    let miss = w.iter().filter(|s| s.ws.is_none()).count();
    if miss > 0 {
        return Err(format!("{miss} 个样本缺内存值"));
    }
    let ts: Vec<i64> = distinct.into_iter().collect();
    let head = ts[0] - a;
    let tail = b - ts[ts.len() - 1];
    if head > EDGE_MS {
        return Err(format!("开头 {:.1} 秒没有样本（至多 {:.1} 秒）", head as f64 / 1000.0, EDGE_MS as f64 / 1000.0));
    }
    if tail > EDGE_MS {
        return Err(format!("结尾 {:.1} 秒没有样本（至多 {:.1} 秒）", tail as f64 / 1000.0, EDGE_MS as f64 / 1000.0));
    }
    let gap = ts.windows(2).map(|p| p[1] - p[0]).max().unwrap_or(0);
    if gap > MAX_GAP_MS {
        return Err(format!("中间断档 {:.1} 秒（至多 {:.1} 秒）", gap as f64 / 1000.0, MAX_GAP_MS as f64 / 1000.0));
    }
    Ok(ts.len())
}
pub const CLIPS: usize = 10;
pub const PLAY_ROUNDS: usize = 5;

pub fn parse_samples(v: &Value) -> Vec<Sample> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| {
            Some(Sample { t: x["t"].as_i64()?, ws: x["ws"].as_f64().filter(|w| w.is_finite() && *w > 0.0), cpu: x["cpu_seconds"].as_f64() })
        })
        .collect()
}

fn pct(v: &[f64], p: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[((p * s.len() as f64).ceil() as usize).max(1) - 1]
}

/// 窗口内样本：均值 MiB、CPU%（按逻辑处理器归一）、样本数；不合格时返回原因（缺 ws、覆盖不足、断档、CPU 计数倒退）
fn window(samples: &[Sample], a: i64, b: i64, lp: f64) -> Result<(usize, f64, Option<f64>), String> {
    let w: Vec<&Sample> = samples.iter().filter(|s| s.t >= a && s.t <= b).collect();
    let distinct: std::collections::BTreeSet<i64> = w.iter().map(|s| s.t).collect();
    if distinct.len() != w.len() {
        return Err(format!("{} 个样本时刻重复", w.len() - distinct.len()));
    }
    if w.len() < MIN_WINDOW_SAMPLES {
        return Err(format!("只有 {} 个样本（至少 {MIN_WINDOW_SAMPLES}）", w.len()));
    }
    let miss = w.iter().filter(|s| s.ws.is_none()).count();
    if miss > 0 {
        return Err(format!("{miss} 个样本缺内存值"));
    }
    coverage(samples, a, b)?;
    let span = w.last().unwrap().t - w.first().unwrap().t;
    if span < MIN_WINDOW_SPAN_MS {
        return Err(format!("样本只覆盖 {:.1} 秒（至少 {} 秒）", span as f64 / 1000.0, MIN_WINDOW_SPAN_MS / 1000));
    }
    let gap = w.windows(2).map(|p| p[1].t - p[0].t).max().unwrap_or(0);
    if gap > MAX_GAP_MS {
        return Err(format!("采样断档 {:.1} 秒（至多 {} 秒）", gap as f64 / 1000.0, MAX_GAP_MS / 1000));
    }
    let mean = w.iter().map(|s| s.ws.unwrap()).sum::<f64>() / w.len() as f64 / 1048576.0;
    let cpu = match (w.first().and_then(|s| s.cpu), w.last().and_then(|s| s.cpu)) {
        (Some(c0), Some(c1)) => {
            if c1 < c0 {
                return Err(format!("CPU 累计时间倒退（{c0:.3} → {c1:.3}）"));
            }
            Some(100.0 * (c1 - c0) / (span as f64 / 1000.0) / lp.max(1.0))
        }
        _ => None,
    };
    Ok((w.len(), mean, cpu))
}

/// 一个有效采样窗口的明细（起止时刻、样本数、最大断档、平均与峰值）
fn window_info(samples: &[Sample], a: i64, b: i64) -> Value {
    let w: Vec<&Sample> = samples.iter().filter(|s| s.t >= a && s.t <= b).collect();
    let gap = w.windows(2).map(|p| p[1].t - p[0].t).max().unwrap_or(0);
    let ws: Vec<f64> = w.iter().filter_map(|s| s.ws).collect();
    json!({"start_ms": a, "end_ms": b, "samples": w.len(), "samples_with_ws": ws.len(), "max_gap_s": gap as f64 / 1000.0,
        "mean_mib": if ws.is_empty() { Value::Null } else { json!(ws.iter().sum::<f64>() / ws.len() as f64 / 1048576.0) },
        "peak_mib": if ws.is_empty() { Value::Null } else { json!(ws.iter().cloned().fold(0.0, f64::max) / 1048576.0) }})
}

/// 单条切换记录是否有效：ok 为真、画面独立核对（got == expect，且都存在）、耗时是有限数值且在 (0, 5000) ms、序号在 0..100。
/// 缺 ms、非数值、0、负值、异常值、错画面却标 ok、序号越界都算失败（不再因缺字段而放过）。
/// U5：另核对实际打开的素材（opened == clip_id，都存在），以及素材 ID 与预期画面码的对应关系（取自 PLAY 逐次记录）。
fn switch_valid(s: &Value, map: &std::collections::BTreeMap<String, String>) -> bool {
    let ms_ok = s["ms"].as_f64().is_some_and(|m| m.is_finite() && m > 0.0 && m < 5000.0);
    let frame_ok = matches!((s["got"].as_str(), s["expect"].as_str()), (Some(g), Some(e)) if g == e);
    let seq_ok = s["i"].as_u64().is_some_and(|i| (i as usize) < SWITCHES_PER_ROUND);
    let opened_ok = matches!((s["clip_id"].as_str(), s["opened"].as_str()), (Some(c), Some(o)) if !c.is_empty() && c == o);
    let map_ok = match (s["clip_id"].as_str(), s["expect"].as_str()) {
        (Some(c), Some(e)) => map.get(c).is_some_and(|x| x == e),
        _ => false,
    };
    s["ok"].as_bool() == Some(true) && ms_ok && frame_ok && seq_ok && opened_ok && map_ok
}

/// W6：切换逐轮对照场景轮转表：第 k 条记录必须是序号 k，目标、读到的画面码、实际打开的素材（经 PLAY 记录的素材 ID → 画面码对应）
/// 都是轮转表第 k 项，各段实际打开次数与轮转表一致；附件声明协议 2 时另核每次切换的首帧（缺帧号也算错）。
fn rotation_problems(play: &Value, sw: &[Value], map: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    let table = scen_strs(&["perf02", "switch_table"]);
    let first = scen_f64(&["perf02", "switch_first_frame"]) as u64;
    let v2 = play["protocol"].as_str() == Some(protocol());
    let mut want: std::collections::BTreeMap<Option<String>, usize> = std::collections::BTreeMap::new();
    for c in &table {
        *want.entry(Some(c.clone())).or_default() += 1;
    }
    let code = |id: &Value| id.as_str().and_then(|c| map.get(c)).cloned();
    for r in 1..=ROUNDS {
        let rs: Vec<&Value> = sw.iter().filter(|s| s["round"].as_u64() == Some(r as u64)).collect();
        let pos_bad = rs.iter().enumerate().filter(|(k, s)| s["i"].as_u64() != Some(*k as u64)).count();
        let tgt_bad = rs
            .iter()
            .enumerate()
            .filter(|(k, s)| {
                let Some(t) = table.get(*k) else { return true };
                s["expect"].as_str() != Some(t.as_str())
                    || s["got"].as_str() != Some(t.as_str())
                    || code(&s["clip_id"]).as_deref() != Some(t.as_str())
                    || code(&s["opened"]).as_deref() != Some(t.as_str())
            })
            .count();
        let mut got: std::collections::BTreeMap<Option<String>, usize> = std::collections::BTreeMap::new();
        for s in &rs {
            *got.entry(code(&s["opened"])).or_default() += 1;
        }
        if pos_bad > 0 || tgt_bad > 0 || got != want {
            let keys: std::collections::BTreeSet<&Option<String>> = got.keys().chain(want.keys()).collect();
            let dev: Vec<String> = keys
                .into_iter()
                .filter(|k| got.get(*k).copied().unwrap_or(0) != want.get(*k).copied().unwrap_or(0))
                .map(|k| format!("{}×{}", k.as_deref().unwrap_or("None"), got.get(k).copied().unwrap_or(0)))
                .collect();
            out.push(format!(
                "第 {r} 轮切换与轮转表不符：序号错位 {pos_bad} 条，目标/实际打开/画面与轮转表不符 {tgt_bad} 条{}",
                if dev.is_empty() {
                    String::new()
                } else {
                    format!("，各段实际打开次数 {}（轮转表每段 {} 次）", dev.join("，"), SWITCHES_PER_ROUND / CLIPS)
                }
            ));
        }
        if v2 {
            let fb = rs.iter().filter(|s| s["frame"].as_u64() != Some(first)).count();
            if fb > 0 {
                out.push(format!("第 {r} 轮 {fb} 次切换的首帧不是第 {first} 帧或缺帧号（协议 {}）", protocol()));
            }
        }
    }
    out
}

/// U5：阶段时刻唯一、顺序正确、窗口不重叠；每轮压力结束到恢复采样开始的静置间隔符合协议（60 秒，容差 55～75 秒）。
fn marks_problems(p2: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let ms: Vec<(String, i64)> =
        p2["marks"].as_array().into_iter().flatten().filter_map(|m| Some((m["name"].as_str()?.to_string(), m["t"].as_i64()?))).collect();
    let mut names: Vec<&str> = ms.iter().map(|x| x.0.as_str()).collect();
    names.sort();
    let n0 = names.len();
    names.dedup();
    if names.len() != n0 {
        out.push(format!("阶段时刻重复 {} 个", n0 - names.len()));
    }
    let get = |n: &str| ms.iter().find(|x| x.0 == n).map(|x| x.1);
    let mut order = vec!["baseline_start".to_string(), "baseline_end".to_string()];
    for r in 1..=ROUNDS {
        for k in ["start", "end", "recovery_start", "recovery_end"] {
            order.push(format!("round{r}_{k}"));
        }
    }
    let mut prev: Option<(String, i64)> = None;
    for n in &order {
        let Some(t) = get(n) else { continue };
        if let Some((pn, pt)) = &prev {
            // 相邻阶段可以首尾相接（上一段结束 = 下一段开始），但不能倒退或重叠
            if t < *pt || (t == *pt && !(pn.ends_with("_end") && n.ends_with("_start"))) {
                out.push(format!("阶段时刻顺序错误：{pn} → {n}"));
            }
        }
        prev = Some((n.clone(), t));
    }
    for r in 1..=ROUNDS {
        if let (Some(e), Some(rs)) = (get(&format!("round{r}_end")), get(&format!("round{r}_recovery_start"))) {
            let idle = rs - e;
            if !(55_000..=75_000).contains(&idle) {
                out.push(format!("第 {r} 轮压力结束到恢复采样的静置 {:.1} 秒（协议 60 秒）", idle as f64 / 1000.0));
            }
        }
    }
    out
}

/// `residue`：退出 10 秒后遗留的本应用进程数（None = 未检查）。
pub fn analyze(play: &Value, samples: &[Sample], lp: f64, residue: Option<i64>, rep: &mut Report) {
    let ev = "play01-diag.json";
    // ---------------- PLAY-01 诊断：10 个不同素材（各有预期画面码），每轮恰好各一次，5 轮齐
    let rounds_cfg = play["config"]["rounds"].as_u64().unwrap_or(0) as usize;
    let clips_cfg = play["config"]["clips"].as_u64().unwrap_or(0) as usize;
    let planned = CLIPS * PLAY_ROUNDS;
    let list = play["samples"].as_array().cloned().unwrap_or_default();
    let mut problems: Vec<String> = Vec::new();
    if rounds_cfg != PLAY_ROUNDS || clips_cfg != CLIPS {
        problems.push(format!("配置为 {clips_cfg} 段 × {rounds_cfg} 轮，要求 {CLIPS} × {PLAY_ROUNDS}"));
    }
    let key = |s: &Value| s["expect"].as_str().map(String::from).or_else(|| s["clip"].as_str().map(String::from));
    // 素材 ID → 预期画面码：所有 PLAY 记录必须一致（同一 ID 不能对应两个画面码，反之亦然）
    let mut map: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    let mut rev: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    // W6：首帧期望来自场景清单（第 0 帧），不由样本或配置自定
    let first_frame = scen_f64(&["play", "first_frame"]) as u64;
    let clips_sc = scen_strs(&["play", "clips"]);
    let order_sc = scen_strs(&["play", "round_order"]);
    let file_pat = scenario()["play"]["file_name"].as_str().expect("bench-scenario.json 缺 file_name");
    let timeout_ms = scen_f64(&["play", "timeout_ms"]);
    if let Some(p) = play.get("protocol") {
        if p.as_str() != Some(protocol()) {
            problems.push(format!("附件声明协议 {p}，场景协议 {}", protocol()));
        }
    }
    if let Some(tf) = play["config"].get("target_frame") {
        if tf.as_u64() != Some(first_frame) {
            problems.push(format!("配置自报首帧期望第 {tf} 帧，场景要求第 {first_frame} 帧（不采信自报期望）"));
        }
    }
    for s in &list {
        if let (Some(c), Some(e)) = (s["clip_id"].as_str(), s["expect"].as_str()) {
            if map.insert(c.to_string(), e.to_string()).is_some_and(|x| x != e)
                || rev.insert(e.to_string(), c.to_string()).is_some_and(|x| x != c)
            {
                problems.push(format!("素材 {c} 与画面码 {e} 的对应关系不一致"));
            }
        }
    }
    let unknown: std::collections::BTreeSet<String> = list
        .iter()
        .map(|s| s["expect"].as_str().map_or_else(|| "None".to_string(), String::from))
        .filter(|e| !clips_sc.contains(e))
        .collect();
    if !unknown.is_empty() {
        problems.push(format!("画面码 {} 不在场景素材 {} 之内", unknown.into_iter().collect::<Vec<_>>().join("/"), clips_sc.concat()));
    }
    let self_exp: std::collections::BTreeSet<String> =
        list.iter().filter_map(|s| s.get("expect_frame")).filter(|f| f.as_u64() != Some(first_frame)).map(|f| f.to_string()).collect();
    if !self_exp.is_empty() {
        problems.push(format!(
            "样本自报首帧期望第 {} 帧，场景要求第 {first_frame} 帧（不采信样本自定期望）",
            self_exp.into_iter().collect::<Vec<_>>().join("/")
        ));
    }
    let off: Vec<&Value> = list.iter().filter(|s| s["code"]["frame"].as_u64() != Some(first_frame)).collect();
    if !off.is_empty() {
        let fr: std::collections::BTreeSet<String> = off.iter().map(|s| s["code"]["frame"].to_string()).collect();
        problems.push(format!("{} 条首帧为第 {} 帧，场景要求第 {first_frame} 帧", off.len(), fr.into_iter().collect::<Vec<_>>().join("/")));
    }
    let mut first_set: Option<std::collections::BTreeSet<String>> = None;
    let mut ok_ms: Vec<f64> = Vec::new();
    let (mut received, mut failed) = (0usize, 0usize);
    for r in 0..PLAY_ROUNDS {
        let rs: Vec<&Value> = list.iter().filter(|s| s["round"].as_u64() == Some(r as u64)).collect();
        let set: std::collections::BTreeSet<String> = rs.iter().filter_map(|s| key(s)).collect();
        if rs.len() != CLIPS || set.len() != CLIPS {
            problems.push(format!("第 {} 轮 {} 条、{} 个不同素材（要求各 {CLIPS}）", r + 1, rs.len(), set.len()));
        }
        let seq: Vec<String> = rs.iter().map(|s| s["expect"].as_str().unwrap_or("None").to_string()).collect();
        if rs.len() == CLIPS && seq != order_sc {
            problems.push(format!("第 {} 轮播放顺序 {} 与场景 {} 不符", r + 1, seq.concat(), order_sc.concat()));
        }
        match &first_set {
            None => first_set = Some(set.clone()),
            Some(f) if *f != set => problems.push(format!("第 {} 轮的素材集合与第 1 轮不同", r + 1)),
            _ => {}
        }
        for s in rs {
            received += 1;
            let ms = s["ms"].as_f64().filter(|m| m.is_finite() && *m > 0.0 && *m < timeout_ms);
            let want_frame = first_frame;
            let name_ok = match (s["clip"].as_str(), s["expect"].as_str()) {
                (Some(n), Some(e)) => n == file_pat.replace("{code}", e),
                _ => false,
            };
            let code_ok = s["correct"].as_bool() == Some(true)
                && s["code"]["id"].as_str().is_some()
                && s["code"]["id"].as_str() == s["expect"].as_str()
                && s["code"]["frame"].as_u64() == Some(want_frame)
                && s["clip_id"].as_str().is_some_and(|c| !c.is_empty())
                && name_ok;
            match (ms, code_ok) {
                (Some(m), true) => ok_ms.push(m),
                _ => failed += 1,
            }
        }
    }
    let stray = list.len() - list.iter().filter(|s| s["round"].as_u64().map_or(false, |r| (r as usize) < PLAY_ROUNDS)).count();
    if stray > 0 {
        problems.push(format!("{stray} 条记录不属于 1～{PLAY_ROUNDS} 轮"));
    }
    let missing = planned.saturating_sub(received);
    let (p50, p95) = if ok_ms.is_empty() { (f64::NAN, f64::NAN) } else { (pct(&ok_ms, 0.5), pct(&ok_ms, 0.95)) };
    let (p50_max, p95_max) = (scen_f64(&["play", "p50_max_ms"]), scen_f64(&["play", "p95_max_ms"]));
    let pass = problems.is_empty() && ok_ms.len() == planned && failed == 0 && missing == 0 && p50 <= p50_max && p95 <= p95_max;
    rep.check_kind(
        "PLAY-01.diag",
        pass,
        "诊断：10 个不同素材 × 5 轮，每轮各一次，画面码与预期一致且 0～5 秒内；帧回调 P50≤300 ms、P95≤750 ms",
        format!(
            "计划 {planned}，收到 {received}，正确 {}，失败 {failed}，缺失 {missing}，P50 {:.1} ms，P95 {:.1} ms{}",
            ok_ms.len(),
            p50,
            p95,
            if problems.is_empty() { String::new() } else { format!("；{}", problems.join("；")) }
        ),
        ev,
        "diagnostic",
    );
    rep.set_metrics(json!({"unit": "次", "planned": planned, "received": received, "ok": ok_ms.len(), "failed": failed, "missing": missing,
        "p50_ms": if p50.is_finite() { json!(p50) } else { Value::Null }, "p95_ms": if p95.is_finite() { json!(p95) } else { Value::Null }}));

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
    let (mut sw_ok, mut sw_failed, mut cc_ok, mut cc_failed) = (0usize, 0usize, 0usize, 0usize);
    for r in 1..=ROUNDS {
        let rs: Vec<&Value> = sw.iter().filter(|s| s["round"].as_u64() == Some(r as u64)).collect();
        let bad = rs.iter().filter(|s| !switch_valid(s, &map)).count();
        let seq_list: Vec<u64> = rs.iter().filter_map(|s| s["i"].as_u64()).collect();
        let seqs: std::collections::BTreeSet<u64> = seq_list.iter().cloned().collect();
        let dup = seq_list.len() - seqs.len();
        let out_of_range = seqs.iter().filter(|i| **i as usize >= SWITCHES_PER_ROUND).count();
        // 重复序号只算一次有效（其余记为失败）
        let valid_unique: std::collections::BTreeSet<u64> =
            rs.iter().filter(|s| switch_valid(s, &map)).filter_map(|s| s["i"].as_u64()).collect();
        sw_ok += valid_unique.len();
        sw_failed += rs.len() - valid_unique.len();
        if rs.len() != SWITCHES_PER_ROUND || seqs.len() != SWITCHES_PER_ROUND || bad > 0 || dup > 0 || out_of_range > 0 {
            problems.push(format!(
                "第 {r} 轮切片 {}/{SWITCHES_PER_ROUND}（不同序号 {}，重复 {dup}，越界 {out_of_range}），无效记录 {bad}",
                rs.len(),
                seqs.len()
            ));
        }
        let rc: Vec<&Value> = cc.iter().filter(|c| c["round"].as_u64() == Some(r as u64)).collect();
        let jobs: std::collections::BTreeSet<&str> = rc.iter().filter_map(|c| c["job_id"].as_str()).collect();
        let good_jobs: std::collections::BTreeSet<&str> = rc
            .iter()
            .filter(|c| {
                c["started"].as_bool() == Some(true)
                    && c["progress_at_cancel"].as_f64().is_some_and(|p| p.is_finite() && p > 0.0)
                    && c["terminal"] == "cancelled"
            })
            .filter_map(|c| c["job_id"].as_str())
            .collect();
        cc_ok += good_jobs.len();
        cc_failed += rc.len() - good_jobs.len();
        let ks: std::collections::BTreeSet<Option<u64>> = rc.iter().map(|c| c["k"].as_u64()).collect();
        let ks_ok = ks == (0..CANCELS_PER_ROUND as u64).map(Some).collect();
        if rc.len() != CANCELS_PER_ROUND || jobs.len() != CANCELS_PER_ROUND || good_jobs.len() != CANCELS_PER_ROUND || !ks_ok {
            problems.push(format!(
                "第 {r} 轮取消 {}/{CANCELS_PER_ROUND}（不同任务 {}），编码已开始后取消且终态为已取消的 {}",
                rc.len(),
                jobs.len(),
                good_jobs.len()
            ));
        }
    }
    problems.extend(rotation_problems(play, &sw, &map));
    problems.extend(marks_problems(p2));
    // 原始采样必须按时间先后（乱序说明采样或拼接出了问题）
    if let Some(i) = samples.windows(2).position(|p| p[1].t < p[0].t) {
        problems.push(format!("进程组样本第 {} 条时间倒退", i + 2));
    }
    // 15 次取消必须是 15 个不同的任务实例（各轮复用同一组 ID 不算）
    let all_jobs: std::collections::BTreeSet<&str> = cc.iter().filter_map(|c| c["job_id"].as_str()).collect();
    if all_jobs.len() != ROUNDS * CANCELS_PER_ROUND {
        problems.push(format!("三轮取消只有 {} 个不同任务（要求 {}）", all_jobs.len(), ROUNDS * CANCELS_PER_ROUND));
    }
    let errs = p2["errors"].as_array().map_or(0, |a| a.len());
    if errs > 0 {
        problems.push(format!("记录到 {errs} 个错误"));
    }
    let mut win = |name: &str, a: &str, b: &str| -> Option<(f64, Option<f64>)> {
        match (mark(a), mark(b)) {
            (Some(x), Some(y)) => match window(samples, x, y, lp) {
                Ok((_, mean, cpu)) => Some((mean, cpu)),
                Err(e) => {
                    problems.push(format!("{name} 采样窗口不合格：{e}"));
                    None
                }
            },
            _ => {
                problems.push(format!("缺少 {name} 的阶段时刻"));
                None
            }
        }
    };
    let mut win_details: Vec<Value> = Vec::new();
    let base = win("基线", "baseline_start", "baseline_end");
    let rec: Vec<Option<(f64, Option<f64>)>> = (1..=ROUNDS)
        .map(|r| win(&format!("第 {r} 轮恢复"), &format!("round{r}_recovery_start"), &format!("round{r}_recovery_end")))
        .collect();
    for r in 1..=ROUNDS {
        let mut d = match (mark(&format!("round{r}_recovery_start")), mark(&format!("round{r}_recovery_end"))) {
            (Some(a), Some(b)) => window_info(samples, a, b),
            _ => json!({"start_ms": null, "end_ms": null, "samples": 0}),
        };
        d["round"] = json!(r);
        d["kind"] = json!("recovery");
        d["valid"] = json!(rec[r - 1].is_some());
        d["cpu_pct"] = json!(rec[r - 1].and_then(|x| x.1));
        if let Some((m, _)) = rec[r - 1] {
            d["mean_mib"] = json!(m);
        }
        win_details.push(d);
    }
    let mut peak_problems = Vec::new();
    let mut peak_valid = 0usize;
    let peaks: Vec<f64> = (1..=ROUNDS)
        .map(|r| match (mark(&format!("round{r}_start")), mark(&format!("round{r}_end"))) {
            (Some(a), Some(b)) => {
                let w: Vec<&Sample> = samples.iter().filter(|s| s.t >= a && s.t <= b).collect();
                let mut d = window_info(samples, a, b);
                d["round"] = json!(r);
                d["kind"] = json!("stress");
                if let Err(e) = coverage(samples, a, b) {
                    peak_problems.push(format!("第 {r} 轮压力窗口不合格：{e}"));
                    d["valid"] = json!(false);
                    d["reason"] = json!(e);
                } else {
                    peak_valid += 1;
                    d["valid"] = json!(true);
                }
                win_details.push(d);
                w.iter().filter_map(|s| s.ws).map(|x| x / 1048576.0).fold(0.0, f64::max)
            }
            _ => {
                peak_problems.push(format!("缺少第 {r} 轮压力区间时刻"));
                0.0
            }
        })
        .collect();
    problems.extend(peak_problems);
    let (mem_max, cpu_max) = (scen_f64(&["perf02", "recovery_mean_max_mib"]), scen_f64(&["perf02", "recovery_cpu_max_pct"]));
    for (i, r) in rec.iter().enumerate() {
        if let Some((m, cpu)) = r {
            if *m > mem_max {
                problems.push(format!("第 {} 轮恢复内存 {m:.1} MiB > {mem_max}", i + 1));
            }
            match cpu {
                Some(c) if *c >= cpu_max => problems.push(format!("第 {} 轮恢复 CPU {c:.3}% ≥ {cpu_max}%", i + 1)),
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
    // 分单位计数：切换（次）、取消（次）、恢复与压力窗口（轮），各自计划/收到/有效/失败/缺失
    let rec_valid = rec.iter().filter(|r| r.is_some()).count();
    let rec_received = win_details.iter().filter(|d| d["kind"] == "recovery" && d["samples"].as_u64().unwrap_or(0) > 0).count();
    let sw_planned = ROUNDS * SWITCHES_PER_ROUND;
    let cc_planned = ROUNDS * CANCELS_PER_ROUND;
    rep.set_metrics(json!({
        "switches": {"unit": "次", "planned": sw_planned, "received": sw.len(), "valid": sw_ok, "failed": sw_failed, "missing": sw_planned.saturating_sub(sw.len())},
        "cancels": {"unit": "次", "planned": cc_planned, "received": cc.len(), "valid": cc_ok, "failed": cc_failed, "missing": cc_planned.saturating_sub(cc.len())},
        "recovery": {"unit": "轮", "planned": ROUNDS, "received": rec_received, "valid": rec_valid, "failed": rec_received.saturating_sub(rec_valid), "missing": ROUNDS - rec_received},
        "stress": {"unit": "轮", "planned": ROUNDS, "valid": peak_valid, "missing": ROUNDS - peak_valid},
        "windows": win_details,
        "baseline_mib": base.map(|b| b.0),
        "rounds": ROUNDS}));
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
        .map(|i| json!({"round": i / 10, "clip": format!("bench-{}.mp4", (b'd' + (i % 10) as u8) as char), "clip_id": format!("c-{}", (b'd' + (i % 10) as u8) as char), "expect": ((b'd' + (i % 10) as u8) as char).to_string(),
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
            let l = ((b'd' + (i % 10) as u8) as char).to_string();
            switches.push(
                json!({"round": r, "i": i, "clip_id": format!("c-{l}"), "opened": format!("c-{l}"), "expect": l, "got": l, "frame": 0, "ok": true, "ms": 50.0}),
            );
        }
        for k in 0..CANCELS_PER_ROUND {
            cancels.push(json!({"round": r, "k": k, "job_id": format!("j{r}{k}"), "started": true, "progress_at_cancel": 0.1, "terminal": "cancelled", "error": null}));
        }
    }
    let play = json!({"protocol": protocol(), "config": {"rounds": 5, "clips": 10}, "found_clips": 10, "planned": 50, "samples": samples_play,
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
        // S8 新增：总数够但覆盖不对
        "one_clip_50" => {
            for s in play["samples"].as_array_mut().unwrap() {
                s["expect"] = json!("d");
                s["clip"] = json!("bench-d.mp4");
                s["code"]["id"] = json!("d");
            }
        }
        "duplicate_fill" => {
            // 第 3 轮少一段、用另一段重复补位（总数仍 50）
            let dup = play["samples"][20].clone();
            play["samples"][21] = dup;
        }
        "negative_ms" => {
            play["samples"][3]["ms"] = json!(-5.0);
        }
        "duplicate_cancel" => {
            let c = play["perf02"]["cancels"].as_array_mut().unwrap();
            let j = c[0]["job_id"].clone();
            c[1]["job_id"] = j;
        }
        "missing_ws" => {
            let marks = play["perf02"]["marks"].as_array().unwrap().clone();
            let t = |n: &str| marks.iter().find(|m| m["name"] == n).unwrap()["t"].as_i64().unwrap();
            let a = t("round1_recovery_start");
            for s in mem.as_array_mut().unwrap() {
                if s["t"].as_i64().unwrap() == a + 10_000 {
                    s.as_object_mut().unwrap().remove("ws");
                }
            }
        }
        "missing_peak_window" => {
            let marks = play["perf02"]["marks"].as_array().unwrap().clone();
            let t = |n: &str| marks.iter().find(|m| m["name"] == n).unwrap()["t"].as_i64().unwrap();
            let (a, b) = (t("round2_start"), t("round2_end"));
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
        "short_dense_window" => {
            // 第 3 轮恢复窗：60 个样本挤在 10 秒内（其余时间无样本）
            let marks = play["perf02"]["marks"].as_array().unwrap().clone();
            let t = |n: &str| marks.iter().find(|m| m["name"] == n).unwrap()["t"].as_i64().unwrap();
            let (a, b) = (t("round3_recovery_start"), t("round3_recovery_end"));
            let mut keep: Vec<Value> = mem
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| {
                    let x = s["t"].as_i64().unwrap();
                    x < a || x > b
                })
                .cloned()
                .collect();
            for k in 0..60 {
                keep.push(json!({"t": a + k * 166, "ws": 70.0 * 1048576.0, "cpu_seconds": 1.0 + k as f64 * 0.0001, "procs": 7}));
            }
            keep.sort_by_key(|s| s["t"].as_i64().unwrap());
            *mem = Value::Array(keep);
        }
        // T5 新增：单条记录字段异常
        "switch_missing_ms" => {
            play["perf02"]["switches"][5].as_object_mut().unwrap().remove("ms");
        }
        "switch_string_ms" => {
            play["perf02"]["switches"][6]["ms"] = json!("50");
        }
        "switch_zero_ms" => {
            play["perf02"]["switches"][7]["ms"] = json!(0.0);
        }
        "switch_negative_ms" => {
            play["perf02"]["switches"][8]["ms"] = json!(-3.0);
        }
        "switch_huge_ms" => {
            play["perf02"]["switches"][9]["ms"] = json!(99999.0);
        }
        "switch_wrong_frame_ok" => {
            play["perf02"]["switches"][10]["got"] = json!("e");
        }
        "switch_dup_seq" => {
            play["perf02"]["switches"][11]["i"] = json!(10);
        }
        "switch_seq_out_of_range" => {
            play["perf02"]["switches"][12]["i"] = json!(150);
        }
        "play_missing_ms" => {
            play["samples"][4].as_object_mut().unwrap().remove("ms");
        }
        "play_string_ms" => {
            play["samples"][5]["ms"] = json!("40");
        }
        "play_zero_ms" => {
            play["samples"][6]["ms"] = json!(0.0);
        }
        // U5：保留 correct/ok 为真，只改原始字段
        "play_frame_8" => {
            play["samples"][0]["code"]["frame"] = json!(8);
        }
        "play_clip_swapped" => {
            // 第 2 条记录的素材 ID 换成第 3 条的（画面码与名称不变）
            let c = play["samples"][2]["clip_id"].clone();
            play["samples"][1]["clip_id"] = c;
        }
        "switch_opened_wrong" => {
            play["perf02"]["switches"][13]["opened"] = json!("c-e");
        }
        "switch_mapping_shift" => {
            // 素材 ID 与实际打开同时错位到另一段，画面码仍按原预期
            play["perf02"]["switches"][14]["clip_id"] = json!("c-f");
            play["perf02"]["switches"][14]["opened"] = json!("c-f");
        }
        "switch_missing_opened" => {
            play["perf02"]["switches"][15].as_object_mut().unwrap().remove("opened");
        }
        "switch_missing_clip_id" => {
            play["perf02"]["switches"][16].as_object_mut().unwrap().remove("clip_id");
        }
        "reuse_recovery_window" => {
            // 第 2、3 轮恢复区间复用第 1 轮的时刻
            let marks = play["perf02"]["marks"].as_array_mut().unwrap();
            let t = |ms: &Vec<Value>, n: &str| ms.iter().find(|m| m["name"] == n).unwrap()["t"].clone();
            let (a, b) = (t(marks, "round1_recovery_start"), t(marks, "round1_recovery_end"));
            for m in marks.iter_mut() {
                let n = m["name"].as_str().unwrap().to_string();
                if n == "round2_recovery_start" || n == "round3_recovery_start" {
                    m["t"] = a.clone();
                }
                if n == "round2_recovery_end" || n == "round3_recovery_end" {
                    m["t"] = b.clone();
                }
            }
        }
        "truncate_peak_half" => {
            // 第 1 轮压力区间结束时刻提前一半（峰值窗被截去一半）
            let marks = play["perf02"]["marks"].as_array_mut().unwrap();
            let s0 = marks.iter().find(|m| m["name"] == "round1_start").unwrap()["t"].as_i64().unwrap();
            let e0 = marks.iter().find(|m| m["name"] == "round1_end").unwrap()["t"].as_i64().unwrap();
            for m in marks.iter_mut() {
                if m["name"] == "round1_end" {
                    m["t"] = json!(s0 + (e0 - s0) / 2);
                }
            }
        }
        "dense_duplicate_times" => {
            // 第 2 轮恢复窗：每个时刻出现两次（样本数够，但真实覆盖只有一半）
            let marks = play["perf02"]["marks"].as_array().unwrap().clone();
            let t = |n: &str| marks.iter().find(|m| m["name"] == n).unwrap()["t"].as_i64().unwrap();
            let (a, b) = (t("round2_recovery_start"), t("round2_recovery_end"));
            let mut keep: Vec<Value> = mem
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| {
                    let x = s["t"].as_i64().unwrap();
                    x < a || x > b
                })
                .cloned()
                .collect();
            for k in 0..31 {
                for _ in 0..2 {
                    keep.push(json!({"t": a + k * 2000, "ws": 70.0 * 1048576.0, "cpu_seconds": 1.0 + k as f64 * 0.0001, "procs": 7}));
                }
            }
            keep.sort_by_key(|s| s["t"].as_i64().unwrap());
            *mem = Value::Array(keep);
        }
        // 第六轮 V4：审核包 retest-bench.py 的三种输入 + 首段缺失、内洞、乱序
        "half_tail_missing" => {
            let (a, b) = mark_pair(play, "round1_start", "round1_end");
            let keep: Vec<Value> = mem
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| {
                    let t = x["t"].as_i64().unwrap();
                    !(a + (b - a) / 2 < t && t <= b)
                })
                .cloned()
                .collect();
            *mem = Value::Array(keep);
        }
        "repeated_job_ids" => {
            let c = play["perf02"]["cancels"].as_array_mut().unwrap();
            let ids: Vec<Value> = c.iter().filter(|x| x["round"] == 1).map(|x| x["job_id"].clone()).collect();
            for (i, x) in c.iter_mut().enumerate() {
                x["job_id"] = ids[i % ids.len()].clone();
            }
        }
        "coincident_stress_points" => {
            let (a, b) = mark_pair(play, "round1_start", "round1_end");
            for x in mem.as_array_mut().unwrap() {
                let t = x["t"].as_i64().unwrap();
                if a < t && t <= b {
                    x["t"] = json!(a + 1000);
                }
            }
        }
        "stress_head_missing" => {
            let (a, _) = mark_pair(play, "round2_start", "round2_end");
            let keep: Vec<Value> = mem
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| {
                    let t = x["t"].as_i64().unwrap();
                    !(a <= t && t < a + 10_000)
                })
                .cloned()
                .collect();
            *mem = Value::Array(keep);
        }
        "recovery_inner_hole" => {
            let (a, _) = mark_pair(play, "round3_recovery_start", "round3_recovery_end");
            let keep: Vec<Value> = mem
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| {
                    let t = x["t"].as_i64().unwrap();
                    !(a + 20_000 < t && t < a + 26_000)
                })
                .cloned()
                .collect();
            *mem = Value::Array(keep);
        }
        "samples_out_of_order" => {
            let m = mem.as_array_mut().unwrap();
            m.swap(100, 101);
        }
        "duplicate_mark" => {
            let marks = play["perf02"]["marks"].as_array_mut().unwrap();
            let m = marks.iter().find(|m| m["name"] == "round2_start").unwrap().clone();
            marks.push(m);
        }
        // 第七轮 W6：审核包 w6-bench.py 的双端变异（向量与期望见 docs/rewrite/tools/bench-vectors.json）
        "w6_switch_one_clip_300" => {
            let sw = play["perf02"]["switches"].as_array_mut().unwrap();
            let first = sw[0].clone();
            for s in sw.iter_mut() {
                for f in ["clip_id", "opened", "expect", "got"] {
                    s[f] = first[f].clone();
                }
            }
        }
        "w6_switch_order_swap" => {
            let sw = play["perf02"]["switches"].as_array_mut().unwrap();
            let (a, b) = (sw[0].clone(), sw[1].clone());
            for f in ["clip_id", "opened", "expect", "got"] {
                sw[0][f] = b[f].clone();
                sw[1][f] = a[f].clone();
            }
        }
        "w6_switch_frame_8" => {
            play["perf02"]["switches"][120]["frame"] = json!(8);
        }
        "w6_switch_frame_missing" => {
            play["perf02"]["switches"][230].as_object_mut().unwrap().remove("frame");
        }
        "w6_play_first_frame_8" => {
            for s in play["samples"].as_array_mut().unwrap() {
                s["code"]["frame"] = json!(8);
                s["expect_frame"] = json!(8);
            }
        }
        "w6_play_target_frame_8" => {
            play["config"]["target_frame"] = json!(8);
        }
        "w6_play_order_swap" => {
            let s = play["samples"].as_array_mut().unwrap();
            s.swap(0, 1);
        }
        "w6_cancels_all_round1" => {
            for c in play["perf02"]["cancels"].as_array_mut().unwrap() {
                c["round"] = json!(1);
            }
        }
        "w6_recovery_round2_512mib" => {
            let (a, b) = mark_pair(play, "round2_recovery_start", "round2_recovery_end");
            for x in mem.as_array_mut().unwrap() {
                let t = x["t"].as_i64().unwrap();
                if a <= t && t <= b {
                    x["ws"] = json!(512.0 * 1048576.0);
                }
            }
        }
        _ => return false,
    }
    true
}

fn mark_pair(play: &Value, a: &str, b: &str) -> (i64, i64) {
    let marks = play["perf02"]["marks"].as_array().unwrap();
    let t = |n: &str| marks.iter().find(|m| m["name"] == n).unwrap()["t"].as_i64().unwrap();
    (t(a), t(b))
}

/// 全部失败注入名（CI 门禁与单元测试共用）
#[cfg_attr(not(test), allow(dead_code))]
pub const INJECTIONS: &[&str] = &[
    "zero_videos",
    "missing_sample",
    "missing_cancel",
    "missing_switch",
    "missing_mem_window",
    "wrong_frame",
    "one_clip_50",
    "duplicate_fill",
    "negative_ms",
    "duplicate_cancel",
    "missing_ws",
    "missing_peak_window",
    "short_dense_window",
    "switch_missing_ms",
    "switch_string_ms",
    "switch_zero_ms",
    "switch_negative_ms",
    "switch_huge_ms",
    "switch_wrong_frame_ok",
    "switch_dup_seq",
    "switch_seq_out_of_range",
    "play_missing_ms",
    "play_string_ms",
    "play_zero_ms",
    "play_frame_8",
    "play_clip_swapped",
    "switch_opened_wrong",
    "switch_mapping_shift",
    "switch_missing_opened",
    "switch_missing_clip_id",
    "reuse_recovery_window",
    "truncate_peak_half",
    "dense_duplicate_times",
    "duplicate_mark",
    "half_tail_missing",
    "repeated_job_ids",
    "coincident_stress_points",
    "stress_head_missing",
    "recovery_inner_hole",
    "samples_out_of_order",
    "w6_switch_one_clip_300",
    "w6_switch_order_swap",
    "w6_switch_frame_8",
    "w6_switch_frame_missing",
    "w6_play_first_frame_8",
    "w6_play_target_frame_8",
    "w6_play_order_swap",
    "w6_cancels_all_round1",
    "w6_recovery_round2_512mib",
];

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
    fn s8_metrics_are_structured() {
        // 49 个成功 + 1 个缺失：收到 49、失败 0、缺失 1，整体不通过
        let (mut p, m) = good_fixture();
        p["samples"].as_array_mut().unwrap().pop();
        let mut rep = Report::default();
        analyze(&p, &parse_samples(&m), 4.0, Some(0), &mut rep);
        let c = rep.cases.iter().find(|c| c.id == "PLAY-01.diag").unwrap();
        assert_eq!(c.status, "FAIL");
        let mt = c.metrics.as_ref().unwrap();
        assert_eq!(
            (mt["received"].as_u64(), mt["failed"].as_u64(), mt["missing"].as_u64(), mt["ok"].as_u64()),
            (Some(49), Some(0), Some(1), Some(49))
        );
    }

    #[test]
    fn v4_legal_variants_still_pass() {
        // 合法短压力窗（20 秒）、轻微抖动（0.6/1.4 秒交替）、本轮真实形态（24 点压力窗）都不能被误杀
        let (mut p, m) = good_fixture();
        {
            let marks = p["perf02"]["marks"].as_array_mut().unwrap();
            let s0 = marks.iter().find(|x| x["name"] == "round1_start").unwrap()["t"].as_i64().unwrap();
            // 压力窗缩短到 20 秒，恢复窗随之前移，静置仍 60 秒
            let shift = 70_000;
            for x in marks.iter_mut() {
                let n = x["name"].as_str().unwrap().to_string();
                if n == "round1_end" {
                    x["t"] = json!(s0 + 20_000);
                } else if n.starts_with("round1_recovery") {
                    x["t"] = json!(x["t"].as_i64().unwrap() - shift);
                }
            }
        }
        assert!(run(&p, &m, Some(0)).iter().all(|(_, s)| s == "PASS"), "短压力窗：{:?}", run(&p, &m, Some(0)));
        let (p, mut m) = good_fixture();
        for (i, x) in m.as_array_mut().unwrap().iter_mut().enumerate() {
            let t = x["t"].as_i64().unwrap();
            x["t"] = json!(t + if i % 2 == 1 { 400 } else { 0 });
        }
        assert!(run(&p, &m, Some(0)).iter().all(|(_, s)| s == "PASS"), "抖动：{:?}", run(&p, &m, Some(0)));
    }

    #[test]
    fn every_injection_blocks_release() {
        for k in INJECTIONS.iter().copied() {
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

    /// W6：双端共用向量——每个向量拒绝的用例集合与原因关键词都与 bench-vectors.json 一致（合格对照全部通过）
    #[test]
    fn w6_shared_vectors_reject_with_expected_reason() {
        let v: Value = serde_json::from_str(VECTORS_JSON).unwrap();
        assert_eq!(v["protocol"].as_str(), Some(protocol()));
        let vs = v["vectors"].as_array().unwrap();
        assert!(vs.len() >= 10, "向量数 {}", vs.len());
        for x in vs {
            let name = x["name"].as_str().unwrap();
            let (mut p, mut m) = good_fixture();
            if name != "control" {
                assert!(inject(name, &mut p, &mut m), "bench.rs 没有实现向量 {name}");
                assert!(INJECTIONS.contains(&name), "{name} 不在 INJECTIONS");
            }
            let mut rep = Report::default();
            analyze(&p, &parse_samples(&m), 4.0, Some(0), &mut rep);
            let mut failed: Vec<&str> = rep.cases.iter().filter(|c| c.status != "PASS").map(|c| c.id.as_str()).collect();
            failed.sort();
            let mut want: Vec<&str> = x["rust_fail"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
            want.sort();
            assert_eq!(failed, want, "向量 {name} 拒绝的用例不符");
            let reason = x["reason"].as_str().unwrap();
            for c in rep.cases.iter().filter(|c| c.status != "PASS") {
                assert!(c.actual.contains(reason), "向量 {name}：{} 的原因不含「{reason}」：{}", c.id, c.actual);
            }
        }
    }

    /// W6：场景清单与代码常量一致（轮转表 = 10 段循环 × 100、首帧 0、查询 50 条）；合法场景改动必须同步两端
    #[test]
    fn w6_scenario_matches_constants() {
        let sc = scenario();
        assert_eq!(scen_strs(&["play", "clips"]).len(), CLIPS);
        assert_eq!(sc["play"]["rounds"].as_u64(), Some(PLAY_ROUNDS as u64));
        assert_eq!(sc["play"]["first_frame"].as_u64(), Some(0));
        assert_eq!(sc["perf02"]["rounds"].as_u64(), Some(ROUNDS as u64));
        assert_eq!(sc["perf02"]["switches_per_round"].as_u64(), Some(SWITCHES_PER_ROUND as u64));
        assert_eq!(sc["perf02"]["cancels_per_round"].as_u64(), Some(CANCELS_PER_ROUND as u64));
        let clips = scen_strs(&["play", "clips"]);
        let table = scen_strs(&["perf02", "switch_table"]);
        assert_eq!(table.len(), SWITCHES_PER_ROUND);
        assert!(table.iter().enumerate().all(|(i, c)| *c == clips[i % CLIPS]));
        assert_eq!(scen_strs(&["search", "query_sequence"]).len(), sc["search"]["queries"].as_u64().unwrap() as usize);
        assert_eq!(sc["sampling"]["edge_ms"].as_i64(), Some(EDGE_MS));
        assert_eq!(sc["sampling"]["max_gap_ms"].as_i64(), Some(MAX_GAP_MS));
        assert_eq!(sc["sampling"]["min_window_samples"].as_u64(), Some(MIN_WINDOW_SAMPLES as u64));
        assert_eq!(sc["sampling"]["min_span_ms"].as_i64(), Some(MIN_WINDOW_SPAN_MS));
    }

    /// W6：应用侧采样（ui/src/lib/bench.ts）声明同一协议版本，并记录每次切换的帧号
    #[test]
    fn w6_app_bench_declares_protocol_and_switch_frame() {
        let ts = include_str!("../../../ui/src/lib/bench.ts");
        assert!(ts.contains(&format!("BENCH_PROTOCOL = '{}'", protocol())), "bench.ts 的协议版本与 bench-scenario.json 不一致");
        assert!(ts.contains("frame: r.code?.frame ?? null"), "bench.ts 的切换记录缺帧号");
    }

    #[test]
    fn t5_units_are_separate() {
        // 正常：300 次切换、15 次取消、3 个恢复窗口
        let (p, m) = good_fixture();
        let mut rep = Report::default();
        analyze(&p, &parse_samples(&m), 4.0, Some(0), &mut rep);
        let mt = rep.cases.iter().find(|c| c.id == "PERF-02.ci").unwrap().metrics.clone().unwrap();
        assert_eq!((mt["switches"]["planned"].as_u64(), mt["switches"]["valid"].as_u64()), (Some(300), Some(300)));
        assert_eq!((mt["cancels"]["planned"].as_u64(), mt["cancels"]["valid"].as_u64()), (Some(15), Some(15)));
        assert_eq!(
            (mt["recovery"]["planned"].as_u64(), mt["recovery"]["valid"].as_u64(), mt["recovery"]["missing"].as_u64()),
            (Some(3), Some(3), Some(0))
        );
        let w = mt["windows"].as_array().unwrap();
        assert_eq!(w.iter().filter(|d| d["kind"] == "recovery").count(), 3);
        assert!(w
            .iter()
            .all(|d| d["samples"].as_u64().unwrap() >= 50 && d["max_gap_s"].as_f64().is_some() && d["start_ms"].as_i64().is_some()));
        // 只少第 2 轮恢复窗口：恢复 计划 3、有效 2、缺失 1；切换与取消照原始记录
        let (p, mut m2) = good_fixture();
        let mut p2 = p.clone();
        assert!(inject("missing_mem_window", &mut p2, &mut m2));
        let mut rep = Report::default();
        analyze(&p2, &parse_samples(&m2), 4.0, Some(0), &mut rep);
        let c = rep.cases.iter().find(|c| c.id == "PERF-02.ci").unwrap();
        assert_eq!(c.status, "FAIL");
        let mt = c.metrics.clone().unwrap();
        assert_eq!(
            (mt["recovery"]["planned"].as_u64(), mt["recovery"]["valid"].as_u64(), mt["recovery"]["missing"].as_u64()),
            (Some(3), Some(2), Some(1))
        );
        assert_eq!(mt["switches"]["valid"].as_u64(), Some(300));
        assert_eq!(mt["cancels"]["valid"].as_u64(), Some(15));
        // 一条切换缺 ms：切换 收到 300、有效 299、失败 1
        let (mut p3, m3) = good_fixture();
        assert!(inject("switch_missing_ms", &mut p3, &mut m3.clone()));
        let mut rep = Report::default();
        analyze(&p3, &parse_samples(&m3), 4.0, Some(0), &mut rep);
        let mt = rep.cases.iter().find(|c| c.id == "PERF-02.ci").unwrap().metrics.clone().unwrap();
        assert_eq!(
            (mt["switches"]["received"].as_u64(), mt["switches"]["valid"].as_u64(), mt["switches"]["failed"].as_u64()),
            (Some(300), Some(299), Some(1))
        );
    }
}
