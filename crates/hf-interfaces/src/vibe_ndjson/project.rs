//! Programmatic monitor events from HarflowMCP backends/vibe.py and normalize.py.
use super::{approval, description, entry_text, limit, nonempty};
use crate::{
    created_at::iso_from_epoch_ms,
    stream_drain::Projected,
    stream_events::{self, ToolCall},
};
use serde_json::Value;
use std::collections::HashSet;

const ID_BYTES: usize = 1 << 20;

#[derive(Default)]
pub(super) struct Effects {
    calls: HashSet<String>,
    results: HashSet<String>,
    bytes: usize,
}

impl Effects {
    pub(super) fn project(&mut self, event: &Value) -> Projected {
        let Ok(ts) = iso_from_epoch_ms(&event["createdAt"]) else {
            return omitted();
        };
        let ts = ts.as_deref();
        let projected = match event["type"].as_str() {
            Some("effect") => return self.effect(event, ts),
            Some("message") => message(event, ts),
            Some("callback") if approval(event) => {
                let text = description(event).map_or_else(
                    || "auto-denied".into(),
                    |description| format!("auto-denied: {description}"),
                );
                Some(stream_events::notice(&text, ts))
            }
            _ => None,
        };
        Projected {
            events: projected.into_iter().collect(),
            omitted: 0,
        }
    }

    fn effect(&mut self, event: &Value, ts: Option<&str>) -> Projected {
        let id = &event["id"];
        if id.is_array() || id.is_object() {
            return omitted();
        }
        let key = id.to_string();
        let new_call = observe(&mut self.calls, &mut self.bytes, &key);
        let state = &event["state"];
        let status = &state["status"];
        if status.is_object() || status.is_array() {
            return omitted();
        }
        let mut events = Vec::new();
        if new_call {
            events.push(call(&event["detail"], id, ts));
        }
        if matches!(status.as_str(), Some("completed" | "failed" | "cancelled"))
            && observe(&mut self.results, &mut self.bytes, &key)
        {
            let output = if state["output"].is_null() {
                &state["error"]
            } else {
                &state["output"]
            };
            events.push(stream_events::tool_result(
                id,
                status == "completed",
                output,
                None,
                ts,
            ));
        }
        Projected { events, omitted: 0 }
    }
}

fn observe(set: &mut HashSet<String>, total: &mut usize, key: &str) -> bool {
    if set.contains(key) {
        return false;
    }
    if key.len() <= ID_BYTES - *total {
        set.insert(key.to_owned());
        *total += key.len();
    }
    true
}

fn omitted() -> Projected {
    Projected {
        events: Vec::new(),
        omitted: 1,
    }
}

fn message(event: &Value, ts: Option<&str>) -> Option<Value> {
    let text = entry_text(event)?;
    match event["role"].as_str() {
        Some("user") if event["source"] == "turn_start" => {
            Some(stream_events::user_message(&text, "initial", ts))
        }
        Some("assistant") if limit(&text).is_some() => Some(stream_events::notice(&text, ts)),
        Some("assistant") => Some(stream_events::assistant_text(&text, None, None, ts)),
        _ => None,
    }
}

fn call(detail: &Value, id: &Value, ts: Option<&str>) -> Value {
    let input = &detail["input"];
    let category = match detail["kind"].as_str() {
        Some("file_read") => "read",
        Some("file_search") => "search",
        Some("file_edit") => "edit",
        Some("file_write") => "write",
        Some("shell") => "shell",
        _ => "other",
    };
    let edit = if category == "edit" {
        input["oldString"].as_str().zip(input["newString"].as_str())
    } else {
        None
    };
    stream_events::tool_call(&ToolCall {
        call_id: id,
        tool: &detail["toolName"],
        category,
        input,
        path: nonempty(&input["filePath"]).or_else(|| nonempty(&input["path"])),
        command: nonempty(&input["command"]),
        cwd: None,
        workdir: None,
        edit,
        source_ts: ts,
    })
}
