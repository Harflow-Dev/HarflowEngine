//! Evidence: HarflowMCP 3ce4b9d backends/antigravity.py.
mod facts;
mod history;
mod project;

use crate::{
    stream_drain::{LineParser, Projected, StreamDrain},
    stream_line::{STREAM_IDENTIFIER_BYTES, valid_string},
};
use hf_application::backend_stream::LineFault;
use hf_domain::{
    stream_observation::{StreamAccumulator, StreamRecord},
    usage_limit::coded_stderr_diagnostic,
};
use serde_json::Value;

pub type AntigravityDrain = StreamDrain<AntigravityParser>;

#[derive(Default)]
pub struct AntigravityParser {
    history: history::History,
    projection: project::Projection,
}

impl LineParser for AntigravityParser {
    fn event(
        &mut self,
        event: &Value,
        acc: &mut StreamAccumulator,
    ) -> Result<Projected, LineFault> {
        let projected = match event["event"].as_str() {
            Some("init") => {
                session(event, acc)?;
                Projected::default()
            }
            Some("step_update") if event["step_update"].is_object() => {
                let step = &event["step_update"];
                session(step, acc)?;
                acc.apply(StreamRecord::TurnActivity);
                self.history.step(step);
                self.projection.step(step)
            }
            Some("result") if event["result"].is_object() => {
                let result = &event["result"];
                let mut history = self.history.result(result);
                facts::observe_result(result, &mut history, acc);
                self.projection.result(result, &history.new_denials, acc)
            }
            _ => Projected::default(),
        };
        Ok(projected)
    }

    fn stderr(&mut self, line: &str, acc: &mut StreamAccumulator) {
        if let Some(diagnostic) = coded_stderr_diagnostic(line) {
            acc.apply(StreamRecord::Diagnostic(diagnostic));
        }
    }
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn session(event: &Value, acc: &mut StreamAccumulator) -> Result<(), LineFault> {
    if acc.session_id.is_none()
        && let Some(id) = nonempty(&event["conversation_id"])
    {
        if !valid_string(id, STREAM_IDENTIFIER_BYTES) {
            return Err(LineFault::Malformed);
        }
        acc.apply(StreamRecord::Session(id.into()));
    }
    Ok(())
}
