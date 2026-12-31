//! 第七轮 A：查询层逐次耗时（后端三段：接收、检索、序列化），按 request_id 记录，输出逐次 JSON 与 P50/P95。
//! 与 `search10k`（台账口径，不改格式）分开：这里走应用命令同一个 `search_json`（附 timing 的 JSON 文本），
//! 并把每次的完整回包另存一份，供前端全链路脚本（e2e/search-bench.cjs）按同一请求号回放、测 5 个界面时点。

use serde_json::{json, Value};
use vm_library::search::{search_json, ClipSummary, Query};

/// 合成索引：固定规则（无随机数），与 `search10k` 用同一份规则。
pub fn synthetic_index(count: usize) -> Vec<ClipSummary> {
    let agents = ["芮娜", "捷风", "霓虹", "贤者", "猎枭", "幽影", "雷兹", "零"];
    let maps = ["天枢云网", "森寒冬港", "日落之城", "幽邃地窟", "隐世修所", "亚海悬城"];
    (0..count)
        .map(|i| ClipSummary {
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
}

/// 与 search10k 相同的分位算法：排序后取第 ceil(p·n) 个
pub fn pct(v: &[f64], p: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[((s.len() as f64 * p).ceil() as usize).max(1) - 1]
}

/// 在一份索引上按顺序跑查询序列（「词|排序」），返回 (逐次记录, 逐次完整回包)。
pub fn run(tag: &str, idx: &[ClipSummary], seq: &[String], limit: usize) -> (Vec<Value>, Vec<Value>) {
    let mut recs = Vec::new();
    let mut resp = Vec::new();
    for (i, item) in seq.iter().enumerate() {
        let (text, sort) = item.rsplit_once('|').expect("查询序列项应为「词|排序」");
        let rid = format!("{tag}-{i:02}");
        let q = Query {
            text: text.into(),
            sort: Some(sort.into()),
            limit,
            seq: i as u64 + 1,
            request_id: Some(rid.clone()),
            ..Default::default()
        };
        // 接收段在这里没有锁竞争：入口与拿到快照之间只有一次 Arc 克隆（与命令层相同的结构）
        let entered = std::time::Instant::now();
        let snap = std::sync::Arc::new(idx);
        let ready = std::time::Instant::now();
        let (s, t) = search_json(&snap, 1, &q, &[], entered, ready);
        let v: Value = serde_json::from_str(&s).expect("回包是合法 JSON");
        assert_eq!(v["request_id"], json!(rid), "请求号原样带回");
        recs.push(json!({
            "request_id": rid, "seq": i + 1, "text": text, "sort": sort,
            "recv_us": t.recv_us, "search_us": t.search_us, "serialize_us": t.serialize_us,
            "backend_us": t.recv_us + t.search_us + t.serialize_us,
            "items": v["items"].as_array().map_or(0, |a| a.len()), "total": v["total"], "bytes": s.len(),
        }));
        resp.push(v);
    }
    (recs, resp)
}

pub fn summarize(recs: &[Value]) -> Value {
    let col = |k: &str| recs.iter().map(|r| r[k].as_f64().unwrap_or(0.0) / 1000.0).collect::<Vec<_>>();
    let mut out = json!({"count": recs.len(), "unit": "ms"});
    for k in ["recv_us", "search_us", "serialize_us", "backend_us"] {
        let v = col(k);
        out[k.trim_end_matches("_us")] = json!({"p50": pct(&v, 0.5), "p95": pct(&v, 0.95), "max": v.iter().cloned().fold(0.0, f64::max)});
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_trace_per_request_ids_segments_and_percentiles() {
        let seq: Vec<String> = crate::bench::scenario()["search"]["query_sequence"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        assert_eq!(seq.len(), 50, "协议 50 次查询");
        let idx = synthetic_index(1000);
        let (recs, resp) = run("t1k", &idx, &seq, 60);
        assert_eq!((recs.len(), resp.len()), (50, 50));
        let ids: std::collections::BTreeSet<_> = recs.iter().map(|r| r["request_id"].as_str().unwrap().to_string()).collect();
        assert_eq!(ids.len(), 50, "每次一个独立请求号");
        for (r, v) in recs.iter().zip(&resp) {
            assert_eq!(r["request_id"], v["timing"]["request_id"]);
            assert_eq!(
                r["backend_us"].as_u64().unwrap(),
                ["recv_us", "search_us", "serialize_us"].iter().map(|k| r[k].as_u64().unwrap()).sum::<u64>()
            );
            // 回包内容与直接调用 search() 一致（附 timing 不改变结果）
            let (text, sort) = (r["text"].as_str().unwrap(), r["sort"].as_str().unwrap());
            let q = Query { text: text.into(), sort: Some(sort.into()), limit: 60, ..Default::default() };
            let plain = vm_library::search::search(&idx, 1, &q, &[]);
            let got: Vec<&str> = v["items"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
            assert_eq!(got, plain.items.iter().map(|c| c.id.as_str()).collect::<Vec<_>>());
            assert_eq!(v["total"].as_u64().unwrap() as usize, plain.total);
        }
        let s = summarize(&recs);
        assert_eq!(s["count"], 50);
        for k in ["recv", "search", "serialize", "backend"] {
            assert!(s[k]["p50"].as_f64().unwrap() <= s[k]["p95"].as_f64().unwrap(), "{k}");
        }
        assert_eq!(pct(&[3.0, 1.0, 2.0, 4.0], 0.5), 2.0);
        assert_eq!(pct(&[3.0, 1.0, 2.0, 4.0], 0.95), 4.0);
    }
}
