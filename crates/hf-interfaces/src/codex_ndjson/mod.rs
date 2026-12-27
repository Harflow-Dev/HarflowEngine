//! Codex exec stdout facts and monitor events. Evidence: HarflowMCP 3ce4b9d backends/codex.py:272-288, 1101-1149.
use crate::{
    stream_diagnostics::error_envelope,
    stream_line::{self, Line, STREAM_IDENTIFIER_BYTES, chars, valid_string},
};
use hf_application::backend_stream::{LineFault, StreamDecoder};
use hf_domain::{
    stream_observation::{FailureDiagnostic, JsonText, StreamRecord, Usage},
    usage_limit::coded_stderr_diagnostic,
};
use serde_json::{Map, Value};

mod denials;
mod drain;
mod ids;
mod project;

pub use drain::{CodexDrain, DrainedLine};
pub use project::Projected;

/// One decoded line: the neutral facts, and the event kept for `project`.
#[derive(Debug)]
pub struct Decoded {
    pub stream: Vec<StreamRecord>,
    value: Option<Value>,
}

#[derive(Default)]
pub struct CodexStreamDecoder {
    ids: ids::Ids,
}

impl CodexStreamDecoder {
    /// Drops ids still staged by an earlier line.
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Decoded, LineFault> {
        self.rollback();
        let (stream, value) = match stream_line::parse(bytes) {
            Line::Blank => (Vec::new(), None),
            Line::Unparsable => (vec![StreamRecord::Unparsable], None),
            Line::RejectedContainer => return Err(LineFault::Malformed),
            Line::Object(event) => (records(&event)?, Some(event)),
        };
        Ok(Decoded { stream, value })
    }
}

impl StreamDecoder for CodexStreamDecoder {
    fn line(&mut self, bytes: &[u8]) -> Result<Vec<StreamRecord>, LineFault> {
        Ok(self.decode(bytes)?.stream)
    }

    fn stderr_line(&self, line: &str) -> Option<FailureDiagnostic> {
        coded_stderr_diagnostic(line)
    }

    fn commit(&mut self) {
        self.ids.commit();
    }
    fn rollback(&mut self) {
        self.ids.rollback();
    }
}

fn records(event: &Value) -> Result<Vec<StreamRecord>, LineFault> {
    let kind = match event.get("type") {
        Some(Value::Array(_) | Value::Object(_)) => return Err(LineFault::Malformed),
        None if is_frame(event) => return Err(LineFault::Malformed),
        Some(Value::String(kind)) => kind.as_str(),
        _ => return Ok(Vec::new()),
    };
    let mut out = Vec::new();
    if let Some(diagnostic) = usage_limit(event, kind) {
        out.push(StreamRecord::Diagnostic(diagnostic));
    }
    match kind {
        "thread.started" => {
            if let Some(id) = event["thread_id"]
                .as_str()
                .filter(|id| valid_string(id, STREAM_IDENTIFIER_BYTES))
            {
                out.push(StreamRecord::Session(id.to_owned()));
            }
        }
        "turn.completed" => out.push(StreamRecord::TurnCompleted {
            usage: event["usage"].as_object().map(usage),
        }),
        "item.completed" => out.extend(item_record(&event["item"])),
        "error" => {
            out.push(StreamRecord::ProvisionalError {
                subtype: kind.to_owned(),
            });
            out.extend(notice(&event["message"]));
        }
        kind if kind.ends_with(".failed") => {
            out.push(StreamRecord::RunFailed {
                subtype: kind.to_owned(),
            });
            out.extend(notice(&event["message"]));
        }
        _ => {}
    }
    Ok(out)
}

fn is_frame(event: &Value) -> bool {
    event["method"].is_string()
        || event.get("id").is_some()
            && (event.get("result").is_some() || event.get("error").is_some())
}

fn item_record(item: &Value) -> Option<StreamRecord> {
    match item["type"].as_str()? {
        "agent_message" => Some(StreamRecord::FinalMessage(
            item["text"].as_str()?.to_owned(),
        )),
        "error" => notice(&item["message"]),
        _ => None,
    }
}

fn notice(message: &Value) -> Option<StreamRecord> {
    Some(StreamRecord::Notice(chars(message.as_str()?, 4096)))
}

fn usage(values: &Map<String, Value>) -> Usage {
    let mut usage = Usage::default();
    for (key, value) in values {
        if matches!(
            key.as_str(),
            "input_tokens" | "cached_input_tokens" | "output_tokens" | "reasoning_output_tokens"
        ) && let Some(count) = value.as_u64()
        {
            usage.tokens.insert(key.clone(), count);
        } else {
            usage.other.insert(key.clone(), JsonText(value.to_string()));
        }
    }
    usage
}

fn usage_limit(event: &Value, kind: &str) -> Option<FailureDiagnostic> {
    let source = match kind {
        "turn.failed" => "stream:turn.failed",
        "error" => "stream:error",
        _ => return None,
    };
    let error = event["error"].as_object()?;
    let code_override = match error.get("codex_error_info") {
        Some(info @ Value::String(_)) => Some(info),
        Some(Value::Object(info)) => info.get("code").filter(|code| !code.is_null()),
        _ => None,
    };
    error_envelope(error, source, code_override)
}
