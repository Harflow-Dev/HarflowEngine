//! Neutral stream facts read from one Claude record.
//! Evidence: HarflowMCP 3ce4b9d backends/claude.py:289, 1318-1409 (`_ingest_system`, `_ingest_result`).
use crate::py_json::{py_str, py_truthy};
use hf_domain::stream_observation::{
    JsonText, ResultClass, ResultFacts, StreamRecord, TerminalResult, UsageDelta,
};
use serde_json::Value;

const USAGE_TOKEN_FIELDS: [&str; 4] = [
    "input_tokens",
    "output_tokens",
    "cache_creation_input_tokens",
    "cache_read_input_tokens",
];
const BACKGROUND_TERMINAL: [&str; 6] = [
    "completed",
    "failed",
    "killed",
    "stopped",
    "cancelled",
    "error",
];

pub(super) fn chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}
fn json_text(value: &Value) -> JsonText {
    JsonText(serde_json::to_string(value).unwrap_or_default())
}
/// A non-bool JSON integer that fits a count; negative or oversized values are ignored (P-P05B-14).
fn count(value: &Value) -> Option<u64> {
    value.as_u64()
}
fn usage_delta(usage: &serde_json::Map<String, Value>) -> UsageDelta {
    let mut delta = UsageDelta::default();
    for (key, value) in usage {
        let field = USAGE_TOKEN_FIELDS.iter().find(|f| **f == key.as_str());
        match (field, value) {
            (Some(field), Value::Number(n)) if n.is_i64() || n.is_u64() => {
                if let Some(c) = count(value) {
                    delta.tokens.push((*field, c));
                }
            }
            _ => delta.other.push((key.clone(), json_text(value))),
        }
    }
    delta
}
/// The ids named by a result's `permission_denials` entries.
pub(super) fn denial_ids(denials: &[Value]) -> Vec<String> {
    denials
        .iter()
        .filter_map(|d| d["tool_use_id"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}
pub(super) fn result_facts(v: &Value) -> ResultFacts {
    let is_error = py_truthy(&v["is_error"]);
    let raw = v.get("subtype");
    let class = match raw.and_then(Value::as_str) {
        Some("error_max_turns") => ResultClass::TurnCap,
        Some("success") if !is_error => ResultClass::Success,
        _ => ResultClass::Error,
    };
    let subtype = raw.map_or_else(|| "unknown".to_owned(), py_str);
    let cost = match &v["total_cost_usd"] {
        Value::Number(n) => n.as_f64(),
        _ => None,
    };
    ResultFacts {
        terminal: TerminalResult {
            subtype: chars(&subtype, 100),
            is_error,
            class,
        },
        summary: v["result"].as_str().map(str::to_owned),
        num_turns: count(&v["num_turns"]),
        cost,
        usage: v["usage"].as_object().map(usage_delta),
        denial_ids: v["permission_denials"]
            .as_array()
            .map_or_else(Vec::new, |d| denial_ids(d)),
    }
}
fn open(v: &Value, id: &str) -> StreamRecord {
    StreamRecord::BackgroundOpened {
        id: id.to_owned(),
        description: chars(&v.get("description").map_or_else(String::new, py_str), 500),
    }
}
/// Init, background lifecycle and the observed Claude Code version, from a `system` record.
pub(super) fn system_records(v: &Value, version: &mut Option<String>) -> Vec<StreamRecord> {
    let task_id = v["task_id"].as_str().filter(|s| !s.is_empty());
    let mut out = Vec::new();
    match v["subtype"].as_str() {
        Some("init") => {
            out.push(StreamRecord::Init {
                mcp_servers: v["mcp_servers"]
                    .is_array()
                    .then(|| json_text(&v["mcp_servers"])),
                tool_count: v["tools"].as_array().map(|t| t.len() as u64),
                model: v["model"]
                    .as_str()
                    .filter(|m| !m.is_empty())
                    .map(|m| chars(m, 256)),
            });
            if let Some(seen) = v["claude_code_version"].as_str().filter(|s| !s.is_empty()) {
                let seen = chars(seen, 64);
                *version = Some(match version.take() {
                    Some(prior) if prior != seen => "mixed".to_owned(),
                    _ => seen,
                });
            }
        }
        Some("task_started") => {
            if let Some(id) = task_id
                && v["is_backgrounded"] == true
            {
                out.push(open(v, id));
            }
        }
        Some("task_updated") => {
            if let Some(id) = task_id {
                let patch = &v["patch"];
                if patch["is_backgrounded"] == true {
                    out.push(open(v, id));
                }
                if patch["status"]
                    .as_str()
                    .is_some_and(|s| BACKGROUND_TERMINAL.contains(&s))
                {
                    out.push(StreamRecord::BackgroundClosed(id.to_owned()));
                }
            }
        }
        Some("task_notification") => {
            if let Some(id) = task_id
                && v["status"]
                    .as_str()
                    .is_some_and(|s| BACKGROUND_TERMINAL.contains(&s))
            {
                out.push(StreamRecord::BackgroundClosed(id.to_owned()));
            }
        }
        _ => (),
    }
    out
}
