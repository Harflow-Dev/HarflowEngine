//! The production Claude stream decoder: tolerant ingest of stdout lines into neutral stream facts.
//! Evidence: HarflowMCP 3ce4b9d stream.py `parse_line`, backends/claude.py `ingest` (1256-1316).
use super::{
    Boundary, Limits,
    denial_store::Denials,
    denials, diagnostics,
    evidence_store::Evidence,
    facts,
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

const DENIAL_LIMIT_NOTICE: &str = "Permission denial details exceeded the decoder limit.";

/// Small scalar replacements only; evidence maps and denial bodies use independent deltas.
/// Staged until `commit`, dropped by `rollback` or the next decode.
#[derive(Default)]
pub(super) struct State {
    pub(super) version: Option<String>,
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
    evidence: Evidence,
    denials: Denials,
    unrendered_events: u64,
}
impl ClaudeStreamDecoder {
    pub fn new(attempt: Id) -> Self {
        Self {
            attempt,
            limits: Limits::stream(),
            committed: State::default(),
            staged: None,
            evidence: Evidence::default(),
            denials: Denials::default(),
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
        self.staged.get_or_insert_with(|| State {
            version: self.committed.version.clone(),
            message_id: self.committed.message_id.clone(),
            block_index: self.committed.block_index,
            results: self.committed.results,
        })
    }
    /// Observed Claude Code version (`"mixed"` when processes disagreed).
    pub fn claude_code_version(&self) -> Option<&str> {
        self.state().version.as_deref()
    }
    /// Denials with classification; `deny_prefixes` are Harflow's own denied Bash prefixes.
    pub fn classified_denials(&self, deny_prefixes: &[&str]) -> Vec<Value> {
        let values: Vec<Value> = self.denials.values().cloned().collect();
        if values.is_empty() && self.denials.overflow {
            return vec![denials::evidence_limit_summary()];
        }
        denials::classify(
            &values,
            &self.evidence.snapshot(self.state().version.clone()),
            deny_prefixes,
        )
    }
    /// Decodes one stdout line (without its newline). Staged state needs `commit` or `rollback`.
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Decoded, LineFault> {
        self.rollback();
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
        let was_overflow = self.denials.overflow;
        let mut stream = self.facts(&value);
        if self.denials.overflow && !was_overflow {
            stream.push(StreamRecord::Notice(DENIAL_LIMIT_NOTICE.to_owned()));
            // Even a refused first body remains explicit neutral denial evidence.
            if !stream.iter().any(|r| matches!(r, StreamRecord::Denials(_))) {
                stream.push(self.denials_record());
            }
        }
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
        if let Some(id) = v["session_id"]
            .as_str()
            .filter(|s| normalize::valid_string(s, self.limits))
        {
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
                let mut version = self.state().version.clone();
                out.extend(facts::system_records(v, &mut version));
                if version != self.state().version {
                    self.work().version = version;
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
        let mut result = facts::result_facts(v);
        if let Some(entries) = v["permission_denials"].as_array() {
            let ids = self.denials.admit(entries);
            for id in ids {
                if !self.evidence.witness(&id) {
                    self.denials.overflow = true;
                }
            }
            out.push(self.denials_record());
        }
        result.denial_ids = self.evidence.witness_ids();
        self.work().results += 1;
        out.push(StreamRecord::Result(result));
    }
    fn denials_record(&self) -> StreamRecord {
        let mut records = self.denials.records();
        if records.is_empty() && self.denials.overflow {
            records.push(Denial {
                tool_use_id: None,
                body: JsonText(
                    serde_json::to_string(&denials::evidence_limit_summary()).unwrap_or_default(),
                ),
            });
        }
        StreamRecord::Denials(records)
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
                        self.evidence
                            .observe_tool(id, &block["name"], &block["input"]);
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
        if let Some(id) = id {
            match &reason {
                Value::String(text) => self.evidence.observe_text(id, text),
                _ => self.evidence.invalidate_text(id),
            }
        }
        let Value::String(text) = &reason else {
            return false;
        };
        if denials::is_refusal(text) {
            if !self.denials.accepts_work() {
                return true;
            }
            let mut denial = Map::new();
            if let Some((name, input)) = id.and_then(|i| self.evidence.tool(i)) {
                denial.insert("tool_name".into(), name.clone());
                denial.insert("tool_input".into(), input.clone());
            }
            denial.insert("tool_use_id".into(), block["tool_use_id"].clone());
            denial.insert("reason".into(), reason.clone());
            denial.insert("source".into(), json!("harness_tool_refusal"));
            self.denials.admit(&[Value::Object(denial)]);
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
                    state.message_id =
                        (id.len() <= super::bounded::ID_BYTES).then(|| id.to_owned());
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
impl StreamDecoder for ClaudeStreamDecoder {
    fn line(&mut self, bytes: &[u8]) -> Result<Vec<StreamRecord>, LineFault> {
        self.decode(bytes).map(|d| d.stream)
    }
    fn stderr_line(&self, line: &str) -> Option<FailureDiagnostic> {
        claude_stderr_diagnostic(line)
    }
    fn commit(&mut self) {
        self.evidence.commit();
        self.denials.commit();
        if let Some(staged) = self.staged.take() {
            self.committed = staged;
        }
    }
    fn rollback(&mut self) {
        self.evidence.rollback();
        self.denials.rollback();
        self.staged = None;
    }
}
