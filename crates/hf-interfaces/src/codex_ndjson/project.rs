//! Codex records as monitor event fields. Evidence: HarflowMCP 3ce4b9d backends/codex.py:197-229, 1184-1385.
use super::{
    CodexStreamDecoder, Decoded,
    ids::{Key, Set},
};
use crate::{
    py_json::py_str,
    stream_events::{self, ToolCall},
    stream_line::STREAM_LINE_LIMIT,
};
use hf_domain::stream_observation::StreamAccumulator;
use serde_json::Value;
use std::collections::HashSet;

/// The event could not be shown. The run and its stream facts are unaffected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unrendered;

impl CodexStreamDecoder {
    /// Event fields (no envelope) for one decoded line, after its stream facts were applied to `acc`.
    /// New call ids stay staged until `commit`.
    pub fn project(
        &mut self,
        decoded: &Decoded,
        acc: &StreamAccumulator,
    ) -> Result<Vec<Value>, Unrendered> {
        let Some(event) = &decoded.value else {
            return Ok(Vec::new());
        };
        let kind = event["type"].as_str().unwrap_or_default();
        let item = &event["item"];
        match kind {
            "item.started" | "item.completed" => self.project_item(item, kind == "item.completed"),
            "turn.completed" => Ok(vec![stream_events::usage(acc, None)]),
            kind if kind == "error" || kind.ends_with(".failed") => {
                Ok(non_empty(&event["message"])
                    .or_else(|| non_empty(&event["error"]["message"]))
                    .map(|text| stream_events::notice(text, None))
                    .into_iter()
                    .collect())
            }
            _ => Ok(Vec::new()),
        }
    }

    fn project_item(&mut self, item: &Value, completed: bool) -> Result<Vec<Value>, Unrendered> {
        let event = match item["type"].as_str() {
            Some("command_execution") => return self.tool(item, completed, true),
            Some("mcp_tool_call") => return self.tool(item, completed, false),
            Some("file_change") => return self.file_changes(item, completed),
            Some("agent_message") if completed => item["text"]
                .as_str()
                .map(|text| stream_events::assistant_text(text, None, None, None)),
            Some("error") if completed => {
                non_empty(&item["message"]).map(|text| stream_events::notice(text, None))
            }
            _ => None,
        };
        Ok(event.into_iter().collect())
    }

    fn tool(
        &mut self,
        item: &Value,
        completed: bool,
        shell: bool,
    ) -> Result<Vec<Value>, Unrendered> {
        let id = &item["id"];
        if id.is_array() || id.is_object() {
            return Err(Unrendered);
        }
        let key = Key::from_scalar(id);
        let mut events = Vec::new();
        if !completed || !self.ids.contains(Set::Started, &key) {
            events.push(tool_call(item, id, shell));
        }
        if completed {
            events.push(if shell {
                shell_result(item, id)
            } else {
                mcp_result(item, id)
            });
        } else {
            self.ids.stage(Set::Started, key);
        }
        Ok(events)
    }

    fn file_changes(&mut self, item: &Value, completed: bool) -> Result<Vec<Value>, Unrendered> {
        let Some(changes) = item["changes"].as_array() else {
            return Ok(Vec::new());
        };
        let prefix = py_str(&item["id"]);
        // Every change repeats the item id, so a long id on many short paths would multiply memory.
        if prefix
            .len()
            .checked_mul(changes.len())
            .is_none_or(|n| n > STREAM_LINE_LIMIT)
        {
            return Err(Unrendered);
        }
        let mut events = Vec::new();
        let mut completed_paths = HashSet::new();
        for change in changes {
            let Some(path) = non_empty(&change["path"]) else {
                continue;
            };
            if completed && !completed_paths.insert(path) {
                continue;
            }
            let composite = format!("{prefix}:{path}");
            let key = Key::Text(composite.clone());
            let id = Value::String(composite);
            if completed {
                if self.ids.contains(Set::Completed, &key) {
                    continue;
                }
                self.ids.stage(Set::Completed, key.clone());
            }
            if !completed || !self.ids.contains(Set::Started, &key) {
                self.ids.stage(Set::Started, key);
                events.push(file_call(change, &id, path));
            }
            if completed {
                events.push(stream_events::tool_result(
                    &id,
                    item["status"] == "completed",
                    &Value::Null,
                    None,
                    None,
                ));
            }
        }
        Ok(events)
    }
}

fn non_empty(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn tool_call(item: &Value, id: &Value, shell: bool) -> Value {
    let (name, category, input) = if shell {
        ("shell".to_owned(), "shell", &item["command"])
    } else {
        (mcp_name(item), "mcp", &item["arguments"])
    };
    stream_events::tool_call(&ToolCall {
        call_id: id,
        tool: &Value::String(name),
        category,
        input,
        path: None,
        command: shell.then(|| input.as_str()).flatten(),
        cwd: shell.then(|| &item["cwd"]),
        workdir: shell.then(|| &item["workdir"]),
        edit: None,
        source_ts: None,
    })
}

fn file_call(change: &Value, id: &Value, path: &str) -> Value {
    stream_events::tool_call(&ToolCall {
        call_id: id,
        tool: &Value::String("file_change".into()),
        category: "edit",
        input: change,
        path: Some(path),
        command: None,
        cwd: None,
        workdir: None,
        edit: None,
        source_ts: None,
    })
}

fn shell_result(item: &Value, id: &Value) -> Value {
    let exit_code = item["exit_code"].as_number();
    let ok =
        exit_code.and_then(serde_json::Number::as_i64) == Some(0) && item["status"] != "failed";
    stream_events::tool_result(id, ok, &item["aggregated_output"], exit_code, None)
}

fn mcp_name(item: &Value) -> String {
    match (item["server"].as_str(), item["tool"].as_str()) {
        (Some(server), Some(tool)) => format!("{server}.{tool}"),
        (Some(name), None) | (None, Some(name)) => name.to_owned(),
        (None, None) => String::new(),
    }
}

fn mcp_result(item: &Value, id: &Value) -> Value {
    let error = &item["error"];
    let ok = item["status"] == "completed" && !error.is_object();
    let output: String = if ok {
        item["result"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect()
    } else {
        error["message"].as_str().unwrap_or_default().to_owned()
    };
    stream_events::tool_result(id, ok, &Value::String(output), None, None)
}
