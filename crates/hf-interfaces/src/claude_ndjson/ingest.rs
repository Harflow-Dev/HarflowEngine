//! The production Claude stream decoder: tolerant ingest of stdout lines into neutral stream facts.
//! Evidence: HarflowMCP 3ce4b9d stream.py `parse_line`, backends/claude.py `ingest` (1256-1316).
use super::{
    Boundary, Limits,
    denials::{self, DenialEvidence},
    diagnostics,
    facts::{self, chars},
    normalize::{self, Mode},
    production::tolerant_boundary,
};
use crate::py_json::py_truthy;
use hf_application::backend_stream::{LineFault, StreamDecoder};
use hf_domain::{
    backend::BackendRecord,
    ownership::Id,
    stream_observation::{Denial, FailureDiagnostic, JsonText, StreamRecord},
    text::py_is_whitespace,
    usage_limit::claude_stderr_diagnostic,
};
use serde_json::{Map, Value, json};
use std::borrow::Cow;

const TOOL_INPUTS_MAX: usize = 1 << 16;
const ERROR_TEXTS_MAX: usize = 256;
const ERROR_TEXT_CHARS: usize = 4096;

/// Decoder state that only `line` writes: staged until `commit`, dropped by `rollback`.
#[derive(Clone, Default)]
pub(super) struct State {
    pub(super) evidence: DenialEvidence,
    pub(super) denials: Vec<Value>,
    pub(super) message_id: Option<String>,
    pub(super) block_index: Option<i64>,
    pub(super) results: u32,
}
/// One decoded line: correlation records, the stream boundary and the neutral facts.
#[derive(Debug)]
pub struct Decoded {
    pub records: Vec<BackendRecord>,
    pub boundary: Boundary,
    pub stream: Vec<StreamRecord>,
    pub(super) value: Option<Value>,
}
impl Decoded {
    fn empty() -> Self {
        Self {
            records: Vec::new(),
            boundary: Boundary::None,
            stream: Vec::new(),
            value: None,
        }
    }
}
pub struct ClaudeStreamDecoder {
    attempt: Id,
    limits: Limits,
    committed: State,
    staged: Option<State>,
    unrendered_events: u64,
}
impl ClaudeStreamDecoder {
    pub fn new(attempt: Id) -> Self {
        Self {
            attempt,
            limits: Limits::stream(),
            committed: State::default(),
            staged: None,
            unrendered_events: 0,
        }
    }
    /// Events dropped because their projection failed (disclosed at terminal projection).
    pub fn unrendered_events(&self) -> u64 {
        self.unrendered_events
    }
    pub fn note_unrendered(&mut self, events: u64) {
        self.unrendered_events = self.unrendered_events.saturating_add(events);
    }
    pub(super) fn state(&self) -> &State {
        self.staged.as_ref().unwrap_or(&self.committed)
    }
    fn work(&mut self) -> &mut State {
        self.staged.get_or_insert_with(|| self.committed.clone())
    }
    /// Observed Claude Code version (`"mixed"` when processes disagreed).
    pub fn claude_code_version(&self) -> Option<&str> {
        self.state().evidence.version.as_deref()
    }
    /// Denials with classification; `deny_prefixes` are Harflow's own denied Bash prefixes.
    pub fn classified_denials(&self, deny_prefixes: &[&str]) -> Vec<Value> {
        denials::classify(&self.state().denials, &self.state().evidence, deny_prefixes)
    }
    /// Decodes one stdout line (without its newline). Staged state needs `commit` or `rollback`.
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Decoded, LineFault> {
        self.staged = None;
        if bytes.len() > self.limits.max_line_bytes {
            return Ok(unparsable());
        }
        let text: Cow<str> = String::from_utf8_lossy(bytes);
        let line = text.trim_matches(py_is_whitespace);
        if line.is_empty() {
            return Ok(Decoded::empty());
        }
        let Ok(Value::Object(object)) = serde_json::from_str::<Value>(line) else {
            return Ok(unparsable());
        };
        let value = Value::Object(object);
        if value["type"] == "result" && self.state().results > 0 {
            return Err(LineFault::Malformed);
        }
        let records = normalize::records(&value, &self.attempt, self.limits, Mode::Tolerant)
            .map_err(|_| LineFault::Malformed)?;
        let boundary = tolerant_boundary(&value).map_err(|_| LineFault::Malformed)?;
        let stream = self.facts(&value);
        Ok(Decoded {
            records,
            boundary,
            stream,
            value: Some(value),
        })
    }
    fn facts(&mut self, v: &Value) -> Vec<StreamRecord> {
        let mut out = Vec::new();
        if let Some(d) = diagnostics::usage_limit(v) {
            out.push(StreamRecord::Diagnostic(d));
        }
        if let Some(id) = v["session_id"].as_str().filter(|s| !s.is_empty()) {
            out.push(StreamRecord::Session(id.to_owned()));
        }
        let main_thread = !v["parent_tool_use_id"]
            .as_str()
            .is_some_and(|p| !p.is_empty());
        match v["type"].as_str() {
            Some("assistant" | "user") => {
                if self.tool_blocks(&v["message"]["content"]) {
                    out.push(self.denials_record());
                }
                if main_thread {
                    out.push(StreamRecord::TurnActivity);
                }
            }
            Some("system") => {
                let mut version = self.state().evidence.version.clone();
                out.extend(facts::system_records(v, &mut version));
                if version != self.state().evidence.version {
                    self.work().evidence.version = version;
                }
            }
            Some("stream_event") => {
                if main_thread {
                    self.stream_state(&v["event"]);
                    out.push(StreamRecord::TurnActivity);
                }
            }
            Some("result") => self.result(v, &mut out),
            _ => (),
        }
        out
    }
    fn result(&mut self, v: &Value, out: &mut Vec<StreamRecord>) {
        let result = facts::result_facts(v);
        let listed = v["permission_denials"].as_array();
        if let Some(entries) = listed {
            let state = self.work();
            state.evidence.result_ids.extend(facts::denial_ids(entries));
            state.denials = union(&state.denials, entries);
            out.push(self.denials_record());
        }
        self.work().results += 1;
        out.push(StreamRecord::Result(result));
    }
    fn denials_record(&self) -> StreamRecord {
        StreamRecord::Denials(
            self.state()
                .denials
                .iter()
                .map(|d| Denial {
                    tool_use_id: d["tool_use_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                    body: JsonText(serde_json::to_string(d).unwrap_or_default()),
                })
                .collect(),
        )
    }
    /// `tool_use` inputs, tool-error texts and harness refusals (claude.py:1263-1281).
    fn tool_blocks(&mut self, content: &Value) -> bool {
        let mut denied = false;
        let Some(blocks) = content.as_array() else {
            return false;
        };
        for block in blocks.iter().filter(|b| b.is_object()) {
            match block["type"].as_str() {
                Some("tool_use") => {
                    if let Some(id) = block["id"].as_str() {
                        let tools = &mut self.work().evidence.tool_inputs;
                        if tools.len() < TOOL_INPUTS_MAX || tools.contains_key(id) {
                            tools.insert(
                                id.to_owned(),
                                (block["name"].clone(), block["input"].clone()),
                            );
                        }
                    }
                }
                Some("tool_result") if py_truthy(&block["is_error"]) => {
                    denied |= self.tool_error(block);
                }
                _ => (),
            }
        }
        denied
    }
    fn tool_error(&mut self, block: &Value) -> bool {
        let reason = tool_result_text(&block["content"]);
        let id = block["tool_use_id"].as_str();
        let state = self.work();
        if let (Value::String(text), Some(id)) = (&reason, id)
            && state.evidence.error_text.len() < ERROR_TEXTS_MAX
        {
            state
                .evidence
                .error_text
                .insert(id.to_owned(), chars(text, ERROR_TEXT_CHARS));
        }
        let Value::String(text) = &reason else {
            return false;
        };
        if denials::is_refusal(text) {
            let mut denial = Map::new();
            if let Some((name, input)) = id.and_then(|i| state.evidence.tool_inputs.get(i)) {
                denial.insert("tool_name".into(), name.clone());
                denial.insert("tool_input".into(), input.clone());
            }
            denial.insert("tool_use_id".into(), block["tool_use_id"].clone());
            denial.insert("reason".into(), reason.clone());
            denial.insert("source".into(), json!("harness_tool_refusal"));
            state.denials = union(&state.denials, &[Value::Object(denial)]);
            return true;
        }
        false
    }
    /// Message id and block index for partial-message streaming; only `line` writes them.
    fn stream_state(&mut self, inner: &Value) {
        match inner["type"].as_str() {
            Some("message_start") => {
                if let Some(id) = inner["message"]["id"].as_str().filter(|s| !s.is_empty()) {
                    let state = self.work();
                    state.message_id = Some(id.to_owned());
                    state.block_index = None;
                }
            }
            Some("content_block_start") => {
                if let Some(index) = inner["index"].as_i64() {
                    self.work().block_index = Some(index);
                }
            }
            _ => (),
        }
    }
}
fn unparsable() -> Decoded {
    Decoded {
        stream: vec![StreamRecord::Unparsable],
        ..Decoded::empty()
    }
}
/// `_tool_result_text`: a string, the joined text blocks of a list, or the content itself.
pub(super) fn tool_result_text(content: &Value) -> Value {
    match content {
        Value::Array(blocks) => Value::String(
            blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect(),
        ),
        other => other.clone(),
    }
}
/// `_union_denials`: distinct denials in first-seen order, later duplicates merged over earlier ones.
fn union(previous: &[Value], new: &[Value]) -> Vec<Value> {
    let mut union: Vec<Value> = Vec::new();
    let mut positions = std::collections::BTreeMap::new();
    for entry in previous.iter().chain(new) {
        let key = match entry["tool_use_id"].as_str().filter(|s| !s.is_empty()) {
            Some(id) if entry.is_object() => format!("tool:{id}"),
            _ => serde_json::to_string(entry).unwrap_or_default(),
        };
        match positions.get(&key) {
            Some(&at) => {
                if let (Value::Object(old), Value::Object(add)) = (&mut union[at], entry) {
                    old.extend(add.clone());
                }
            }
            None => {
                positions.insert(key, union.len());
                union.push(entry.clone());
            }
        }
    }
    union
}
impl StreamDecoder for ClaudeStreamDecoder {
    fn line(&mut self, bytes: &[u8]) -> Result<Vec<StreamRecord>, LineFault> {
        self.decode(bytes).map(|d| d.stream)
    }
    fn stderr_line(&self, line: &str) -> Option<FailureDiagnostic> {
        claude_stderr_diagnostic(line)
    }
    fn commit(&mut self) {
        if let Some(staged) = self.staged.take() {
            self.committed = staged;
        }
    }
    fn rollback(&mut self) {
        self.staged = None;
    }
}
