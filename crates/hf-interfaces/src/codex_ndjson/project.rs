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

const MAX_CHANGES: usize = 1024;

#[derive(Debug, Default)]
pub struct Projected {
    pub events: Vec<Value>,
    pub omitted: usize,
}

impl Projected {
    fn rendered(events: Vec<Value>) -> Self {
        Self { events, omitted: 0 }
    }

    fn omitted(omitted: usize) -> Self {
        Self {
            events: Vec::new(),
            omitted,
        }
    }
}

impl CodexStreamDecoder {
    /// Event fields (no envelope) for one decoded line, after its stream facts were applied to `acc`.
    /// New call ids stay staged until `commit`.
    pub fn project(&mut self, decoded: &Decoded, acc: &StreamAccumulator) -> Projected {
        let Some(event) = &decoded.value else {
            return Projected::default();
        };
        let kind = event["type"].as_str().unwrap_or_default();
        let item = &event["item"];
        match kind {
            "item.started" | "item.completed" => self.project_item(item, kind == "item.completed"),
            "turn.completed" => Projected::rendered(vec![stream_events::usage(acc, None)]),
            kind if kind == "error" || kind.ends_with(".failed") => Projected::rendered(
                non_empty(&event["message"])
                    .or_else(|| non_empty(&event["error"]["message"]))
                    .map(|text| stream_events::notice(text, None))
                    .into_iter()
                    .collect(),
            ),
            _ => Projected::default(),
        }
    }

    fn project_item(&mut self, item: &Value, completed: bool) -> Projected {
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
        Projected::rendered(event.into_iter().collect())
    }

    fn tool(&mut self, item: &Value, completed: bool, shell: bool) -> Projected {
        let id = &item["id"];
        if id.is_array() || id.is_object() {
            return Projected::omitted(1);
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
        Projected::rendered(events)
    }

    fn file_changes(&mut self, item: &Value, completed: bool) -> Projected {
        let Some(changes) = item["changes"].as_array() else {
            return Projected::default();
        };
        let prefix = py_str(&item["id"]);
        // The rendered call ids repeat the prefix once per selected change.
        if prefix.len().saturating_mul(changes.len().min(MAX_CHANGES)) > STREAM_LINE_LIMIT {
            return Projected::omitted(changes.len());
        }
        let (selected, omitted) = self.select_changes(changes, &prefix, completed);
        let mut events = Vec::new();
        for change in selected {
            let composite = format!("{prefix}:{}", change.path);
            let key = Key::Text(composite.clone());
            let id = Value::String(composite);
            if completed {
                self.ids.stage(Set::Completed, key.clone());
            }
            if !completed || !change.started {
                self.ids.stage(Set::Started, key);
                events.push(file_call(change.value, &id, change.path));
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
        Projected { events, omitted }
    }

    fn select_changes<'a>(
        &self,
        changes: &'a [Value],
        prefix: &str,
        completed: bool,
    ) -> (Vec<Change<'a>>, usize) {
        let prioritize = completed && changes.len() > MAX_CHANGES;
        // One key per change is bounded only for short lists. Longer ones compare borrowed paths.
        let remembered = |set| {
            if prioritize {
                self.ids.file_paths(set, prefix)
            } else {
                HashSet::new()
            }
        };
        let (started_paths, done_paths) = (remembered(Set::Started), remembered(Set::Completed));
        let known = |set, paths: &HashSet<&str>, path: &str| {
            if prioritize {
                paths.contains(path)
            } else {
                self.ids
                    .contains(set, &Key::Text(format!("{prefix}:{path}")))
            }
        };
        // Borrow paths from the bounded input line to count distinct omissions exactly.
        let mut seen = HashSet::new();
        let mut preferred = Vec::new();
        let mut other = Vec::new();
        let mut eligible = 0;
        for value in changes {
            let Some(path) = non_empty(&value["path"]) else {
                continue;
            };
            if completed && (known(Set::Completed, &done_paths, path) || !seen.insert(path)) {
                continue;
            }
            eligible += 1;
            let started = completed && known(Set::Started, &started_paths, path);
            let candidates = if prioritize && started {
                &mut preferred
            } else {
                &mut other
            };
            if candidates.len() < MAX_CHANGES {
                candidates.push(Change {
                    value,
                    path,
                    started,
                });
            }
        }
        preferred.extend(other.into_iter().take(MAX_CHANGES - preferred.len()));
        let omitted = eligible - preferred.len();
        (preferred, omitted)
    }
}

struct Change<'a> {
    value: &'a Value,
    path: &'a str,
    started: bool,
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
