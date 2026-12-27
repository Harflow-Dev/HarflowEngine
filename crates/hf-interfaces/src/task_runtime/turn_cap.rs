//! Exact host-attested strict root turn-cap settlement.
pub use super::quota::QuotaSettlementFacts as TurnCapSettlementFacts;
use hf_application::{
    backend_stream::{BackendStreamPolicy, settle_status},
    task_runtime::{InvalidIntent, TerminalProjectionFacts, TerminalProjectionValidator},
};
use hf_domain::{
    process::ProcessExit,
    stream_observation::{ExitObservation, ResultClass, StreamAccumulator, TerminalResult},
    task_lifecycle::{LifecycleEvidence, ResultWitness},
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedTurnCap {
    pub terminal: TerminalResult,
    pub result: ResultWitness,
    pub start: u64,
}
/// Called only after strict whole-line admission; this extracts the retained subtype fact.
pub fn root_turn_cap(line: &[u8]) -> Option<TerminalResult> {
    if line.len() > crate::claude_ndjson::STRICT_WIRE_LINE_LIMIT {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    if value["type"] != "result"
        || value["subtype"] != "error_max_turns"
        || !value["parent_tool_use_id"].is_null()
    {
        return None;
    }
    Some(TerminalResult {
        subtype: "error_max_turns".into(),
        is_error: value["is_error"].as_bool()?,
        class: ResultClass::TurnCap,
    })
}
fn is_turn_cap(cap: &CapturedTurnCap) -> bool {
    cap.terminal.class == ResultClass::TurnCap
        && cap.terminal.subtype == "error_max_turns"
        && !cap.result.success
}
pub fn turn_cap_terminal_status(
    policy: &dyn BackendStreamPolicy,
    cap: &CapturedTurnCap,
    exit: ProcessExit,
) -> Result<&'static str, InvalidIntent> {
    if !is_turn_cap(cap) {
        return Err(InvalidIntent);
    }
    let exit = match exit {
        ProcessExit::Code(n) => ExitObservation::Code(n),
        ProcessExit::Signal(n) => ExitObservation::Signal(n),
        ProcessExit::Unobserved => return Err(InvalidIntent),
    };
    let acc = StreamAccumulator {
        terminal: Some(cap.terminal.clone()),
        is_error: Some(cap.terminal.is_error),
        ..StreamAccumulator::default()
    };
    Ok(settle_status(policy, &acc, exit, false, false).as_str())
}
pub fn terminal_projection_with_turn_cap(
    f: &TerminalProjectionFacts<'_>,
    cap: &CapturedTurnCap,
) -> Result<(Vec<u8>, Vec<u8>), InvalidIntent> {
    if !is_turn_cap(cap)
        || f.initial.backend != "claude"
        || f.initial.status != "timed_out"
        || !f.output_drained
    {
        return Err(InvalidIntent);
    }
    super::terminal::terminal_projection_bytes(f)
}
pub struct CanonicalTurnCapTerminalProjection<'a> {
    pub policy: &'a dyn BackendStreamPolicy,
    pub cap: &'a CapturedTurnCap,
    pub settlement: TurnCapSettlementFacts<'a>,
}
impl TerminalProjectionValidator for CanonicalTurnCapTerminalProjection<'_> {
    fn validate(
        &self,
        e: &LifecycleEvidence,
        f: &TerminalProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        event: &[u8],
        seq: u64,
    ) -> Result<(), InvalidIntent> {
        let s = &self.settlement;
        let o = s.final_observation;
        let cap = self.cap;
        let code = match o.exit {
            ProcessExit::Code(n) => i64::from(n),
            ProcessExit::Signal(n) => -i64::from(n),
            ProcessExit::Unobserved => return Err(InvalidIntent),
        };
        if f.initial.task != &e.binding.task
            || e.cancel.is_some()
            || &e.observation != s.previous
            || s.previous.result.as_ref() != Some(&cap.result)
            || o.result.as_ref() != Some(&cap.result)
            || cap.result.turn != e.binding.attempt
            || cap.result.success
            || cap.start >= cap.result.source_end
            || cap.result.source_end - cap.start
                > crate::claude_ndjson::STRICT_WIRE_LINE_LIMIT as u64
            || cap.result.source_end > s.stdout_end
            || s.previous.stdout_end != s.stdout_end
            || o.stdout_end != s.stdout_end
            || s.previous.stderr_end != s.stderr_end
            || o.stderr_end != s.stderr_end
            || s.previous.capture_known_loss
            || s.previous.observation_gap
            || o.capture_known_loss
            || o.observation_gap
            || !o.drained
            || !o.input_closed
            || f.exit_code != code
            || turn_cap_terminal_status(self.policy, cap, o.exit)? != f.initial.status
        {
            return Err(InvalidIntent);
        }
        let mut expected = s.previous.clone();
        expected.exit = o.exit;
        expected.drained = true;
        expected.input_closed = true;
        if expected != *o {
            return Err(InvalidIntent);
        }
        let (h, st) = terminal_projection_with_turn_cap(f, cap)?;
        if h != header || st != status || super::task_finished_observed(f, seq, o)? != event {
            return Err(InvalidIntent);
        }
        Ok(())
    }
}
