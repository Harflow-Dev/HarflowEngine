//! Host-attested captured quota diagnostics; validation does not re-read raw capture.
use hf_application::{
    backend_stream::{BackendStreamPolicy, settle_status},
    task_runtime::{InvalidIntent, TerminalProjectionFacts, TerminalProjectionValidator},
};
use hf_domain::{
    process::ProcessExit,
    stream_observation::{
        DiagnosticSource, ExitObservation, FailureDiagnostic, ResetAt, StreamAccumulator,
    },
    task_lifecycle::{ExecutionObservation, LifecycleEvidence},
    usage_limit::{USAGE_LIMIT_REASON, valid_reset_text},
};
use serde_json::{Value, json};

pub const STDERR_LINE_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedQuotaDiagnostic {
    pub diagnostic: FailureDiagnostic,
    pub start: u64,
    pub end: u64,
}
pub struct QuotaSettlementFacts<'a> {
    pub previous: &'a ExecutionObservation,
    pub final_observation: &'a ExecutionObservation,
    pub stdout_end: u64,
    pub stderr_end: u64,
}
pub struct CanonicalQuotaTerminalProjection<'a> {
    pub policy: &'a dyn BackendStreamPolicy,
    pub diagnostic: &'a CapturedQuotaDiagnostic,
    pub settlement: QuotaSettlementFacts<'a>,
}
fn reset_value(reset: &ResetAt) -> Option<Value> {
    match reset {
        ResetAt::Number(raw) => {
            let value: Value = serde_json::from_str(&raw.0).ok()?;
            match value {
                Value::Number(ref n) if n.as_f64().is_some_and(f64::is_finite) => Some(value),
                _ => None,
            }
        }
        ResetAt::Text(text) if valid_reset_text(text) => Some(Value::String(text.clone())),
        _ => None,
    }
}
fn supported(backend: &str, d: &FailureDiagnostic) -> bool {
    matches!(backend, "claude" | "codex")
        && d.category == "usage_limit"
        && d.reason == USAGE_LIMIT_REASON
        && match d.source {
            DiagnosticSource::Stderr => d.reset_at.is_none(),
            DiagnosticSource::Stream(source)
                if match backend {
                    "claude" => matches!(source, "stream:rate_limit_event" | "stream:error"),
                    "codex" => matches!(source, "stream:turn.failed" | "stream:error"),
                    _ => false,
                } =>
            {
                d.reset_at.as_ref().is_none_or(|r| reset_value(r).is_some())
            }
            _ => false,
        }
}
fn source_range(d: &CapturedQuotaDiagnostic, s: &QuotaSettlementFacts<'_>) -> bool {
    let (limit, end) = match d.diagnostic.source {
        DiagnosticSource::Stderr => (STDERR_LINE_LIMIT as u64 + 1, s.stderr_end),
        DiagnosticSource::Stream(
            "stream:rate_limit_event" | "stream:error" | "stream:turn.failed",
        ) => (
            crate::claude_ndjson::STRICT_WIRE_LINE_LIMIT as u64,
            s.stdout_end,
        ),
        _ => return false,
    };
    d.start < d.end && d.end - d.start <= limit && d.end <= end
}
pub fn quota_terminal_status(
    backend: &str,
    policy: &dyn BackendStreamPolicy,
    diagnostic: &CapturedQuotaDiagnostic,
    exit: ProcessExit,
) -> Result<&'static str, InvalidIntent> {
    if !supported(backend, &diagnostic.diagnostic) {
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
pub fn terminal_projection_with_quota(
    facts: &TerminalProjectionFacts<'_>,
    diagnostic: &CapturedQuotaDiagnostic,
) -> Result<(Vec<u8>, Vec<u8>), InvalidIntent> {
    if facts.initial.status != "failed" || !supported(facts.initial.backend, &diagnostic.diagnostic)
    {
        return Err(InvalidIntent);
    }
    let baseline = super::terminal_projection_with_intent(facts, None, None)?;
    let mut value: Value = serde_json::from_slice(&baseline.0).map_err(|_| InvalidIntent)?;
    let d = &diagnostic.diagnostic;
    let source = match d.source {
        DiagnosticSource::Stderr => "stderr",
        DiagnosticSource::Stream(source) => source,
    };
    let mut projected = json!({"category":d.category,"reason":d.reason,"source":source});
    if let Some(reset) = &d.reset_at {
        projected["reset_at"] = reset_value(reset).ok_or(InvalidIntent)?;
    }
    value["failure_diagnostic"] = projected;
    let bytes = serde_json::to_vec(&value).map_err(|_| InvalidIntent)?;
    if bytes.len() > 16_384 {
        return Ok(baseline);
    }
    Ok((bytes.clone(), bytes))
}
impl TerminalProjectionValidator for CanonicalQuotaTerminalProjection<'_> {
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
            || !source_range(self.diagnostic, s)
            || facts.exit_code != code
            || !facts.output_drained
            || facts.initial.status != "failed"
            || quota_terminal_status(facts.initial.backend, self.policy, self.diagnostic, o.exit)?
                != facts.initial.status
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
        let (h, s) = terminal_projection_with_quota(facts, self.diagnostic)?;
        if h != header || s != status || super::task_finished_observed(facts, seq, o)? != event_body
        {
            return Err(InvalidIntent);
        }
        Ok(())
    }
}
