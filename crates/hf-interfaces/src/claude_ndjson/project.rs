//! Claude records as monitor event fields. Evidence: HarflowMCP 3ce4b9d backends/claude.py:296-358, 1445-1624.
//! Reads decoder state only; `line` is the sole writer, so a failed projection leaves no partial state.
use super::ingest::{ClaudeStreamDecoder, Decoded, State, tool_result_text};
use crate::{
    py_json::py_truthy,
    stream_events::{self, ToolCall},
};
use hf_domain::stream_observation::StreamAccumulator;
use serde_json::Value;

fn category(name: &Value) -> &'static str {
    match name.as_str() {
        None => "other",
        Some(n) if n.starts_with("mcp__") => "mcp",
        Some("Read" | "NotebookRead") => "read",
        Some("Grep" | "Glob" | "LS") => "search",
        Some("Edit" | "MultiEdit" | "NotebookEdit") => "edit",
        Some("Write") => "write",
        Some("Bash" | "BashOutput" | "KillShell" | "KillBash") => "shell",
        Some("WebFetch" | "WebSearch") => "web",
        Some(_) => "other",
    }
}
fn non_empty<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input[key].as_str().filter(|s| !s.is_empty())
}
fn path(input: &Value) -> Option<&str> {
    ["file_path", "notebook_path", "path"]
        .iter()
        .find_map(|k| non_empty(input, k))
}
fn count(value: &Value) -> Option<i64> {
    value.as_i64()
}
impl ClaudeStreamDecoder {
    /// Event fields (no envelope) for one decoded line, after its stream facts were applied to `acc`.
    pub fn project(&self, decoded: &Decoded, acc: &StreamAccumulator) -> Vec<Value> {
        let Some(v) = decoded.value.as_ref() else {
            return Vec::new();
        };
        let ts = v["timestamp"].as_str().filter(|s| !s.is_empty());
        let subagent = v["parent_tool_use_id"]
            .as_str()
            .is_some_and(|p| !p.is_empty());
        match v["type"].as_str() {
            Some("assistant") => assistant(v, self.state(), ts, subagent),
            Some("user") => user(v, ts, subagent),
            Some("stream_event") => delta(v, self.state(), ts, subagent),
            Some("result") => vec![stream_events::usage(acc, ts)],
            _ => Vec::new(),
        }
    }
}
fn delta(v: &Value, state: &State, ts: Option<&str>, subagent: bool) -> Vec<Value> {
    let inner = &v["event"];
    let delta = &inner["delta"];
    if !inner.is_object()
        || subagent
        || inner["type"] != "content_block_delta"
        || delta["type"] != "text_delta"
    {
        return Vec::new();
    }
    let Some(text) = delta["text"].as_str() else {
        return Vec::new();
    };
    vec![stream_events::assistant_delta(
        text,
        state.message_id.as_deref(),
        count(&inner["index"]),
        ts,
    )]
}
fn assistant(v: &Value, state: &State, ts: Option<&str>, subagent: bool) -> Vec<Value> {
    let message = &v["message"];
    let Some(content) = message["content"].as_array() else {
        return Vec::new();
    };
    let message_id = message["id"]
        .as_str()
        .filter(|id| !id.is_empty() && Some(*id) == state.message_id.as_deref());
    let block_index = if message_id.is_some() && content.len() == 1 {
        state.block_index
    } else {
        None
    };
    let mut events = Vec::new();
    for block in content.iter().filter(|b| b.is_object()) {
        match block["type"].as_str() {
            Some("text") if !subagent => {
                if let Some(text) = block["text"].as_str() {
                    events.push(stream_events::assistant_text(
                        text,
                        message_id,
                        block_index,
                        ts,
                    ));
                }
            }
            Some("tool_use") => {
                let input = &block["input"];
                let edit = match (
                    block["name"].as_str(),
                    input["old_string"].as_str(),
                    input["new_string"].as_str(),
                ) {
                    (Some("Edit"), Some(old), Some(new)) => Some((old, new)),
                    _ => None,
                };
                events.push(stream_events::tool_call(&ToolCall {
                    call_id: &block["id"],
                    tool: &block["name"],
                    category: category(&block["name"]),
                    input,
                    path: path(input),
                    command: non_empty(input, "command"),
                    cwd: None,
                    workdir: None,
                    edit,
                    source_ts: ts,
                }));
            }
            _ => (),
        }
    }
    events
}
fn user(v: &Value, ts: Option<&str>, subagent: bool) -> Vec<Value> {
    let message = &v["message"];
    let hidden = subagent || py_truthy(&v["isSynthetic"]);
    if let Some(text) = message["content"].as_str() {
        return if hidden {
            Vec::new()
        } else {
            vec![stream_events::user_message(text, "initial", ts)]
        };
    }
    let Some(content) = message["content"].as_array() else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for block in content.iter().filter(|b| b.is_object()) {
        match block["type"].as_str() {
            Some("tool_result") => events.push(stream_events::tool_result(
                &block["tool_use_id"],
                !py_truthy(&block["is_error"]),
                &tool_result_text(&block["content"]),
                None,
                ts,
            )),
            Some("text") if !hidden => {
                if let Some(text) = block["text"].as_str() {
                    events.push(stream_events::user_message(text, "initial", ts));
                }
            }
            _ => (),
        }
    }
    events
}
