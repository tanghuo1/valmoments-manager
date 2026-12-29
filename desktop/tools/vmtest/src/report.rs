//! summary.json 结构：每条 case 有 id/status/expected/actual/evidence/reason。

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct Case {
    pub id: String,
    pub status: String,
    pub expected: String,
    pub actual: String,
    pub evidence: String,
    pub reason: String,
    pub kind: String,
    /// 结构化次数（计划、收到、成功、失败、缺失），台账据此填次数，不从文字里猜
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<serde_json::Value>,
}

#[derive(Default)]
pub struct Report {
    pub cases: Vec<Case>,
}

impl Report {
    pub fn check(&mut self, id: &str, ok: bool, expected: impl Into<String>, actual: impl Into<String>, evidence: &str) -> bool {
        let (e, a) = (expected.into(), actual.into());
        println!("[{}] {id}: 预期 {e} | 实际 {a}", if ok { "PASS" } else { "FAIL" });
        self.cases.push(Case {
            id: id.into(),
            status: if ok { "PASS" } else { "FAIL" }.into(),
            expected: e,
            actual: a,
            evidence: evidence.into(),
            reason: String::new(),
            kind: "automated".into(),
            metrics: None,
        });
        ok
    }
    pub fn check_kind(
        &mut self,
        id: &str,
        ok: bool,
        expected: impl Into<String>,
        actual: impl Into<String>,
        evidence: &str,
        kind: &str,
    ) -> bool {
        let r = self.check(id, ok, expected, actual, evidence);
        self.cases.last_mut().unwrap().kind = kind.into();
        r
    }
    pub fn set_metrics(&mut self, m: serde_json::Value) {
        if let Some(c) = self.cases.last_mut() {
            c.metrics = Some(m);
        }
    }
    pub fn blocked(&mut self, id: &str, reason: &str) {
        println!("[BLOCKED] {id}: {reason}");
        self.cases.push(Case {
            id: id.into(),
            status: "BLOCKED".into(),
            expected: String::new(),
            actual: String::new(),
            evidence: String::new(),
            reason: reason.into(),
            kind: "environment".into(),
            metrics: None,
        });
    }
    pub fn failed(&self) -> usize {
        self.cases.iter().filter(|c| c.status == "FAIL").count()
    }
    pub fn blocked_count(&self) -> usize {
        self.cases.iter().filter(|c| c.status == "BLOCKED").count()
    }
    pub fn write(&self, dir: &Path, suite: &str, env: serde_json::Value) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let v = serde_json::json!({
            "suite": suite,
            "environment": env,
            "passed": self.cases.iter().filter(|c| c.status == "PASS").count(),
            "failed": self.failed(),
            "blocked": self.blocked_count(),
            "cases": self.cases,
        });
        std::fs::write(dir.join(format!("{suite}-cases.json")), serde_json::to_string_pretty(&v).unwrap())
    }
    /// 0 全过；1 有失败；2 有缺测（失败优先）。
    pub fn exit_code(&self) -> i32 {
        if self.failed() > 0 {
            1
        } else if self.blocked_count() > 0 {
            2
        } else {
            0
        }
    }
}
