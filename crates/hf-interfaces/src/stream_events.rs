//! Backend-neutral monitor event builders. Evidence: HarflowMCP 3ce4b9d backends/normalize.py:17-210.
//! Each builder returns the event's fields (without the envelope), `kind` included.
use crate::py_json::{py_dumps, py_str, py_truthy};
use hf_domain::stream_observation::StreamAccumulator;
use serde_json::{Map, Value, json};

pub const INPUT_PREVIEW_BYTES: usize = 2 * 1024;
pub const EDIT_TEXT_BYTES: usize = 8 * 1024;
pub const OUTPUT_TAIL_BYTES: usize = 4 * 1024;
const CATEGORIES: [&str; 8] = [
    "read", "search", "edit", "write", "shell", "mcp", "web", "other",
];

/// The first `limit` bytes of the UTF-8 text, never splitting a character.
pub fn truncate_head(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}
/// The last `limit` bytes of the UTF-8 text, never splitting a character.
pub fn truncate_tail(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}
/// A string stays as is; anything else renders as sorted, non-ASCII-preserving JSON.
pub fn preview(value: &Value) -> String {
    let text = match value {
        Value::String(s) => s.clone(),
        other => py_dumps(other, false),
    };
    truncate_head(&text, INPUT_PREVIEW_BYTES)
}
fn coerce_id(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        other => py_str(other),
    }
}
fn with_ts(mut event: Map<String, Value>, source_ts: Option<&str>) -> Value {
    if let Some(ts) = source_ts {
        event.insert("source_ts".into(), json!(ts));
    }
    Value::Object(event)
}
pub struct ToolCall<'a> {
    pub call_id: &'a Value,
    pub tool: &'a Value,
    pub category: &'a str,
    pub input: &'a Value,
    pub path: Option<&'a str>,
    pub command: Option<&'a str>,
    pub cwd: Option<&'a Value>,
    pub workdir: Option<&'a Value>,
    pub edit: Option<(&'a str, &'a str)>,
    pub source_ts: Option<&'a str>,
}
pub fn tool_call(call: &ToolCall) -> Value {
    let category = if CATEGORIES.contains(&call.category) {
        call.category
    } else {
        "other"
    };
    let mut event = Map::new();
    event.insert("kind".into(), json!("tool_call"));
    event.insert("call_id".into(), json!(coerce_id(call.call_id)));
    event.insert("tool".into(), json!(coerce_id(call.tool)));
    event.insert("category".into(), json!(category));
    event.insert("input_preview".into(), json!(preview(call.input)));
    if let Some(path) = call.path.filter(|p| !p.is_empty()) {
        event.insert("path".into(), json!(path));
    }
    if let Some(command) = call.command.filter(|c| !c.is_empty()) {
        event.insert("command".into(), json!(command));
    }
    let directory = [
        call.cwd,
        call.workdir,
        call.input.get("cwd"),
        call.input.get("workdir"),
    ]
    .into_iter()
    .flatten()
    .find(|v| py_truthy(v));
    if let Some(Value::String(dir)) = directory {
        event.insert("cwd".into(), json!(dir));
    }
    if let Some((old, new)) = call.edit {
        event.insert(
            "edit".into(),
            json!({"old": truncate_head(old, EDIT_TEXT_BYTES), "new": truncate_head(new, EDIT_TEXT_BYTES)}),
        );
    }
    with_ts(event, call.source_ts)
}
pub fn tool_result(
    call_id: &Value,
    ok: bool,
    output: &Value,
    exit_code: Option<&serde_json::Number>,
    source_ts: Option<&str>,
) -> Value {
    let text = match output {
        Value::String(s) => s.clone(),
        other if py_truthy(other) => py_dumps(other, false),
        _ => String::new(),
    };
    let mut event = Map::new();
    event.insert("kind".into(), json!("tool_result"));
    event.insert("call_id".into(), json!(coerce_id(call_id)));
    event.insert("ok".into(), json!(ok));
    event.insert(
        "output_tail".into(),
        json!(truncate_tail(&text, OUTPUT_TAIL_BYTES)),
    );
    if let Some(code) = exit_code.filter(|n| n.is_i64() || n.is_u64()) {
        event.insert("exit_code".into(), json!(code));
    }
    with_ts(event, source_ts)
}
fn text_event(
    kind: &str,
    text: &str,
    message_id: Option<&str>,
    block_index: Option<i64>,
    source_ts: Option<&str>,
) -> Value {
    let mut event = Map::new();
    event.insert("kind".into(), json!(kind));
    event.insert("text".into(), json!(text));
    if let Some(id) = message_id {
        event.insert("message_id".into(), json!(id));
    }
    if let Some(index) = block_index {
        event.insert("block_index".into(), json!(index));
    }
    with_ts(event, source_ts)
}
pub fn assistant_text(
    text: &str,
    message_id: Option<&str>,
    block_index: Option<i64>,
    source_ts: Option<&str>,
) -> Value {
    text_event("assistant_text", text, message_id, block_index, source_ts)
}
pub fn assistant_delta(
    text: &str,
    message_id: Option<&str>,
    block_index: Option<i64>,
    source_ts: Option<&str>,
) -> Value {
    text_event("assistant_delta", text, message_id, block_index, source_ts)
}
pub fn user_message(text: &str, source: &str, source_ts: Option<&str>) -> Value {
    let mut event = Map::new();
    event.insert("kind".into(), json!("user_message"));
    event.insert("text".into(), json!(text));
    event.insert("source".into(), json!(source));
    with_ts(event, source_ts)
}
pub fn notice(text: &str, source_ts: Option<&str>) -> Value {
    text_event("notice", text, None, None, source_ts)
}
/// The accumulator's cumulative usage, read after the line was applied.
pub fn usage(acc: &StreamAccumulator, source_ts: Option<&str>) -> Value {
    let usage = acc.usage.as_ref().map_or(Value::Null, |u| {
        let mut map = Map::new();
        for (key, count) in &u.tokens {
            map.insert(key.clone(), json!(count));
        }
        for (key, text) in &u.other {
            map.insert(
                key.clone(),
                serde_json::from_str(&text.0).unwrap_or(Value::Null),
            );
        }
        Value::Object(map)
    });
    let mut event = Map::new();
    event.insert("kind".into(), json!("usage"));
    event.insert("usage".into(), usage);
    event.insert(
        "total_cost_usd".into(),
        acc.total_cost_usd
            .and_then(serde_json::Number::from_f64)
            .map_or(Value::Null, Value::Number),
    );
    event.insert("num_turns".into(), json!(acc.num_turns));
    with_ts(event, source_ts)
}
