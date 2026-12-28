//! Programmatic stream facts from HarflowMCP backends/vibe.py.
mod denials;
mod diagnostics;
mod project;

use crate::{
    stream_drain::{LineParser, Projected, StreamDrain},
    stream_line::{STREAM_IDENTIFIER_BYTES, chars, valid_string},
};
use hf_application::backend_stream::LineFault;
use hf_domain::{
    stream_observation::{StreamAccumulator, StreamRecord, TurnRecord},
    text::py_is_whitespace,
};
use serde_json::Value;

/// Leaves room for the rest of the refusal warning within a 4,096-character notice.
const ACTION_CHARS: usize = 3800;

pub type VibeDrain = StreamDrain<VibeParser>;

#[derive(Default)]
pub struct VibeParser {
    turn_id: Option<String>,
    denials: denials::Denials,
    effects: project::Effects,
    payment_pending: bool,
}

impl LineParser for VibeParser {
    fn event(
        &mut self,
        event: &Value,
        facts: &mut StreamAccumulator,
    ) -> Result<Projected, LineFault> {
        diagnostics::observe_event(event, facts);
        if facts.session_id.is_none()
            && let Some(id) = nonempty(&event["sessionId"])
        {
            facts.apply(StreamRecord::Session(identifier(id)?));
        }

        let turn_id = nonempty(&event["turnId"]);
        let kind = event["type"].as_str();
        if kind == Some("message")
            && event["role"] == "user"
            && event["source"] == "turn_start"
            && let Some(id) = turn_id
            && Some(id) != self.turn_id.as_deref()
        {
            self.turn_id = Some(identifier(id)?);
            self.denials = denials::Denials::default();
            facts.apply(StreamRecord::Turn(TurnRecord::Started));
        }
        if turn_id.is_none() || turn_id != self.turn_id.as_deref() {
            return Ok(Projected::default());
        }

        let session = &event["sessionId"];
        let same_session = match facts.session_id.as_deref() {
            Some(id) => session.as_str() == Some(id),
            None => session.is_null(),
        };
        match kind {
            Some("effect") if same_session && denials::effect_error(event).is_some() => {
                self.observe_denial(event, facts);
            }
            Some("callback") if (same_session || session.is_null()) && approval(event) => {
                self.observe_denial(event, facts);
            }
            Some("message") if event["role"] == "assistant" => {
                if let Some(text) = entry_text(event) {
                    let record = match limit(&text) {
                        Some(turn_cap) => TurnRecord::LimitReached {
                            notice: chars(&text, 4096),
                            turn_cap,
                        },
                        None => TurnRecord::Answered(text),
                    };
                    facts.apply(StreamRecord::Turn(record));
                }
            }
            _ => {}
        }
        Ok(self.effects.project(event))
    }

    fn stderr(&mut self, line: &str, facts: &mut StreamAccumulator) {
        diagnostics::observe_stderr(line, facts, &mut self.payment_pending);
    }
}

impl VibeParser {
    fn observe_denial(&mut self, event: &Value, facts: &mut StreamAccumulator) {
        if self.denials.record(event, &mut facts.denials) {
            let action = chars(description(event).unwrap_or("an action"), ACTION_CHARS);
            let warning = format!(
                "An action was refused (`{action}`) and no assistant response followed it. A clean \
                 exit is reported completed despite this; for an editing task, check the worktree — the \
                 requested changes may not all have landed."
            );
            facts.apply(StreamRecord::Turn(TurnRecord::Refused { warning }));
        }
    }
}

fn identifier(id: &str) -> Result<String, LineFault> {
    if valid_string(id, STREAM_IDENTIFIER_BYTES) {
        Ok(id.to_owned())
    } else {
        Err(LineFault::Malformed)
    }
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn approval(event: &Value) -> bool {
    event["detail"]["kind"] == "approval"
}

fn description(event: &Value) -> Option<&str> {
    nonempty(&event["detail"]["effect"]["input"]["command"]).or_else(|| nonempty(&event["title"]))
}

fn entry_text(event: &Value) -> Option<String> {
    let mut parts = event["content"]
        .as_array()?
        .iter()
        .filter_map(|part| part["text"].as_str());
    let mut text = parts.next()?.to_owned();
    text.extend(parts);
    Some(text)
}

fn limit(text: &str) -> Option<bool> {
    let content = text
        .trim_matches(py_is_whitespace)
        .strip_prefix("<vibe_stop_event>")?
        .strip_suffix("</vibe_stop_event>")?;
    Some(
        content
            .strip_prefix("Turn limit of ")
            .and_then(|rest| rest.strip_suffix(" reached"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit())),
    )
}
