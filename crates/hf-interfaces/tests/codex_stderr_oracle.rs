//! Codex exec stderr facts compared with the recorded Python engine.
#![allow(clippy::unwrap_used)]

use hf_domain::stream_observation::{DiagnosticSource, StreamAccumulator};
use hf_interfaces::codex_ndjson::CodexDrain;
use serde_json::{Value, json};

const CASES: &str = include_str!("fixtures/codex_stderr_oracle/cases.json");

fn facts(acc: &StreamAccumulator) -> Value {
    let denials: Vec<Value> = acc
        .denials
        .iter()
        .map(|denial| {
            assert_eq!(denial.tool_use_id, None);
            serde_json::from_str(&denial.body.0).unwrap()
        })
        .collect();
    let diagnostic = acc.failure_diagnostic.as_ref().map(|found| {
        assert_eq!(found.source, DiagnosticSource::Stderr);
        assert_eq!(found.reset_at, None);
        json!({"category": found.category, "reason": found.reason, "source": "stderr"})
    });
    json!({
        "denials": denials,
        "diagnostic": diagnostic,
        "error_result_seen": acc.error_result_seen,
    })
}

#[test]
fn codex_exec_stderr_matches_python() {
    let cases: Vec<Value> = serde_json::from_str(CASES).unwrap();
    assert!(!cases.is_empty());
    for case in &cases {
        let mut drain = CodexDrain::default();
        let marks: Vec<bool> = case["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| drain.feed_stderr_line(line.as_str().unwrap()))
            .collect();
        let mut actual = facts(drain.facts());
        actual["id"] = case["id"].clone();
        actual["lines"] = case["lines"].clone();
        actual["marks"] = json!(marks);
        assert_eq!(&actual, case);
    }
}
