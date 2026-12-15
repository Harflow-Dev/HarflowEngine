//! Host-attested stderr diagnostics; validation does not re-read raw capture.
use hf_application::{
    backend_stream::{BackendStreamPolicy, settle_status},
    task_runtime::{InvalidIntent, TerminalProjectionFacts, TerminalProjectionValidator},
};
use hf_domain::{
    process::ProcessExit,
    stream_observation::{DiagnosticSource, ExitObservation, FailureDiagnostic, StreamAccumulator},
    task_lifecycle::{ExecutionObservation, LifecycleEvidence},
    usage_limit::USAGE_LIMIT_REASON,
};
use serde_json::{Value, json};

pub const STDERR_LINE_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StderrDiagnostic {
    pub diagnostic: FailureDiagnostic,
    pub start: u64,
    pub end: u64,
}
pub struct StderrSettlementFacts<'a> {
    pub previous: &'a ExecutionObservation,
    pub final_observation: &'a ExecutionObservation,
    pub stdout_end: u64,
    pub stderr_end: u64,
}
pub struct CanonicalStderrTerminalProjection<'a> {
    pub policy: &'a dyn BackendStreamPolicy,
    pub diagnostic: &'a StderrDiagnostic,
    pub settlement: StderrSettlementFacts<'a>,
}
fn supported(d: &FailureDiagnostic) -> bool {
    d.category == "usage_limit"
        && d.reason == USAGE_LIMIT_REASON
        && d.source == DiagnosticSource::Stderr
        && d.reset_at.is_none()
}
pub fn stderr_terminal_status(
    policy: &dyn BackendStreamPolicy,
    diagnostic: &StderrDiagnostic,
    exit: ProcessExit,
) -> Result<&'static str, InvalidIntent> {
    if !supported(&diagnostic.diagnostic) {
        return Err(InvalidIntent);
    }
    let exit = match exit {
        ProcessExit::Code(n) => ExitObservation::Code(n),
        ProcessExit::Signal(n) => ExitObservation::Signal(n),
        ProcessExit::Unobserved => return Err(InvalidIntent),
    };
    let acc = StreamAccumulator {
        failure_diagnostic: Some(diagnostic.diagnostic.clone()),
        ..StreamAccumulator::default()
    };
    Ok(settle_status(policy, &acc, exit, false, false).as_str())
}
pub fn terminal_projection_with_stderr(
    facts: &TerminalProjectionFacts<'_>,
    diagnostic: &StderrDiagnostic,
) -> Result<(Vec<u8>, Vec<u8>), InvalidIntent> {
    if facts.initial.backend != "claude"
        || facts.initial.status != "failed"
        || !supported(&diagnostic.diagnostic)
    {
        return Err(InvalidIntent);
    }
    let baseline = super::terminal_projection_with_intent(facts, None, None)?;
    let mut value: Value = serde_json::from_slice(&baseline.0).map_err(|_| InvalidIntent)?;
    value["failure_diagnostic"] = json!({"category":diagnostic.diagnostic.category,
        "reason":diagnostic.diagnostic.reason,"source":"stderr"});
    let bytes = serde_json::to_vec(&value).map_err(|_| InvalidIntent)?;
    if bytes.len() > 16_384 {
        return Ok(baseline);
    }
    Ok((bytes.clone(), bytes))
}
impl TerminalProjectionValidator for CanonicalStderrTerminalProjection<'_> {
    fn validate(
        &self,
        evidence: &LifecycleEvidence,
        facts: &TerminalProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        event_body: &[u8],
        seq: u64,
    ) -> Result<(), InvalidIntent> {
        let s = &self.settlement;
        let o = s.final_observation;
        let code = match o.exit {
            ProcessExit::Code(n) => i64::from(n),
            ProcessExit::Signal(n) => -i64::from(n),
            ProcessExit::Unobserved => return Err(InvalidIntent),
        };
        if evidence.cancel.is_some()
            || &evidence.observation != s.previous
            || s.previous.stdout_end != s.stdout_end
            || s.previous.stderr_end != s.stderr_end
            || o.stdout_end != s.stdout_end
            || o.stderr_end != s.stderr_end
            || s.previous.capture_known_loss
            || s.previous.observation_gap
            || o.capture_known_loss
            || o.observation_gap
            || !o.drained
            || !o.input_closed
            || self.diagnostic.start >= self.diagnostic.end
            || self.diagnostic.end - self.diagnostic.start > STDERR_LINE_LIMIT as u64 + 1
            || self.diagnostic.end > s.stderr_end
            || facts.exit_code != code
            || !facts.output_drained
            || facts.initial.backend != "claude"
            || facts.initial.status != "failed"
            || stderr_terminal_status(self.policy, self.diagnostic, o.exit)? != facts.initial.status
        {
            return Err(InvalidIntent);
        }
        let mut reconstructed = s.previous.clone();
        reconstructed.exit = o.exit;
        reconstructed.drained = true;
        reconstructed.input_closed = true;
        if reconstructed != *o {
            return Err(InvalidIntent);
        }
        let (h, s) = terminal_projection_with_stderr(facts, self.diagnostic)?;
        if h != header || s != status || super::task_finished_observed(facts, seq, o)? != event_body
        {
            return Err(InvalidIntent);
        }
        Ok(())
    }
}
