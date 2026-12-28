//! Evidence: HarflowMCP 3ce4b9d backends/{antigravity,normalize}.py.
use super::{facts, nonempty};
use crate::{
    py_json::{py_str, py_truthy},
    stream_drain::Projected,
    stream_events::{self as events, ToolCall},
};
use hf_domain::{stream_observation::StreamAccumulator, text::py_is_blank};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const KEY_BYTES: usize = 1 << 20;
const TEXT_BYTES: usize = 8 << 20;
const PENDING_WRITES: usize = 1024;

#[derive(Default)]
pub(super) struct Projection {
    called: HashSet<String>,
    called_bytes: usize,
    pending: Vec<String>,
    pending_bytes: usize,
    answers: Answers,
}

#[derive(Default)]
struct Answers {
    texts: HashMap<String, String>,
    bytes: usize,
    suppressed: bool,
    answered: bool,
}

impl Projection {
    pub(super) fn step(&mut self, step: &Value) -> Projected {
        let mut events = Vec::new();
        let conversation = &step["conversation_id"];
        match step["step_type"].as_str() {
            Some("agent_response") => {
                let id = format!("{}:{}", py_str(conversation), py_str(&step["step_index"]));
                let message = conversation.is_string().then_some(id.as_str());
                self.answers.project(step, &id, message, &mut events);
            }
            Some("tool") => {
                let id = format!("{}:{}", py_str(conversation), py_str(&step["step_index"]));
                self.tool(step, &id, &mut events);
            }
            _ => {}
        }
        Projected { events, omitted: 0 }
    }

    fn tool(&mut self, step: &Value, id: &str, events: &mut Vec<Value>) {
        let info = &step["tool_info"];
        let tool = if py_truthy(&step["tool_name"]) {
            &step["tool_name"]
        } else {
            &info["name"]
        };
        let category = category(tool);
        let call_id = json!(id);
        if !self.called.contains(id) {
            if self.called_bytes + id.len() <= KEY_BYTES {
                self.called.insert(id.to_owned());
                self.called_bytes += id.len();
            }
            events.push(tool_call(info, &call_id, tool, category));
        }
        let state = step["state"].as_str();
        let output = &info["output"];
        // agy 1.2.14 reads DONE even for a denied write; the newer names read ERROR.
        if state == Some("DONE")
            && matches!(category, "write" | "edit")
            && !matches!(tool.as_str(), Some("write_file" | "edit_file"))
            && !py_truthy(output)
        {
            if self.pending.len() < PENDING_WRITES && self.pending_bytes + id.len() <= KEY_BYTES {
                self.pending.push(id.to_owned());
                self.pending_bytes += id.len();
            }
        } else if matches!(state, Some("DONE" | "ERROR")) {
            let error = info["error"].as_object();
            let ok = state == Some("DONE") && error.is_none_or(serde_json::Map::is_empty);
            let text = nonempty(output).or_else(|| nonempty(&info["error"]["message"]));
            events.push(events::tool_result(&call_id, ok, &json!(text), None, None));
        }
    }

    pub(super) fn result(
        &mut self,
        result: &Value,
        new_denials: &[&Value],
        acc: &StreamAccumulator,
    ) -> Projected {
        let mut denied_write = false;
        for entry in facts::denied(result) {
            let action = &entry["action"];
            if action.is_array() || action.is_object() {
                return Projected {
                    events: Vec::new(),
                    omitted: 1,
                };
            }
            denied_write |= action == "write_file";
        }
        let success = result["status"] == "SUCCESS";
        let mut events = Vec::new();
        let output = if denied_write {
            json!("denied by agy's permission layer")
        } else {
            Value::Null
        };
        for id in self.pending.drain(..) {
            if denied_write || success {
                events.push(events::tool_result(
                    &json!(id),
                    !denied_write,
                    &output,
                    None,
                    None,
                ));
            }
        }
        self.pending_bytes = 0;
        let answered = std::mem::take(&mut self.answers.answered);
        self.answers.suppressed = false;
        if !answered
            && let Some(text) = result["response"]
                .as_str()
                .filter(|text| !py_is_blank(text))
        {
            events.push(events::assistant_text(text, None, None, None));
        }
        events.extend(
            facts::notices(result, new_denials)
                .take(facts::MAX_NOTICES)
                .map(|notice| events::notice(&notice, None)),
        );
        events.push(events::usage(acc, None));
        Projected { events, omitted: 0 }
    }
}

impl Answers {
    fn project(&mut self, step: &Value, id: &str, message: Option<&str>, events: &mut Vec<Value>) {
        if let Some(delta) = nonempty(&step["text_delta"]) {
            events.push(events::assistant_delta(delta, message, Some(0), None));
            self.append(id, delta);
        }
        if step["state"] == "DONE"
            && let Some(text) = self.texts.remove(id)
        {
            self.bytes -= id.len() + text.len();
            if !py_is_blank(&text) {
                self.answered = true;
                events.push(events::assistant_text(&text, message, Some(0), None));
            }
        }
    }

    fn append(&mut self, id: &str, delta: &str) {
        if self.suppressed {
            return;
        }
        let key_bytes = if self.texts.contains_key(id) {
            0
        } else {
            id.len()
        };
        let added = key_bytes + delta.len();
        if self.bytes + added > TEXT_BYTES {
            self.texts = HashMap::new();
            self.bytes = 0;
            self.suppressed = true;
            self.answered = false;
        } else {
            self.bytes += added;
            self.texts.entry(id.to_owned()).or_default().push_str(delta);
        }
    }
}

fn tool_call(info: &Value, id: &Value, tool: &Value, category: &str) -> Value {
    let empty = json!({});
    let parameters = &info["parameters"];
    let parameters = if parameters.is_object() {
        parameters
    } else {
        &empty
    };
    events::tool_call(&ToolCall {
        call_id: id,
        tool,
        category,
        input: parameters,
        path: ["TargetFile", "AbsolutePath", "Path", "File"]
            .iter()
            .find_map(|key| nonempty(&parameters[*key])),
        command: nonempty(&parameters["CommandLine"]),
        cwd: None,
        workdir: None,
        edit: None,
        source_ts: None,
    })
}

fn category(tool: &Value) -> &'static str {
    match tool.as_str() {
        Some("read_file" | "view_file" | "read_url_content" | "read_resource") => "read",
        Some("grep_search" | "find_by_name" | "list_dir") => "search",
        Some("write_file" | "write_to_file") => "write",
        Some(
            "edit_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "sed_file"
            | "notebook_edit",
        ) => "edit",
        Some("run_command" | "send_command_input" | "command_status") => "shell",
        Some("search_web" | "open_browser_url") => "web",
        Some(name) if name.starts_with("browser_") => "web",
        _ => "other",
    }
}
