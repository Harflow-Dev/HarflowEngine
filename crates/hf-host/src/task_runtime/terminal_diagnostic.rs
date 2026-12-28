//! Selection and canonical projection of acknowledged quota evidence.
use super::{writer_finish::TerminalMode, writer_service::Runtime};
use hf_domain::{
    task_lifecycle::{ExecutionObservation, LifecycleEvidence},
    task_runtime::SettlementAttestation,
};
use hf_interfaces::task_runtime::*;
impl Runtime {
    pub(super) fn final_diagnostic(
        &self,
        evidence: &LifecycleEvidence,
        observation: &ExecutionObservation,
        mode: TerminalMode,
    ) -> Option<CapturedQuotaDiagnostic> {
        (mode == TerminalMode::Ordinary
            && !self.stream.background()
            && evidence.cancel.is_none()
            && clean_diagnostic_observation(&evidence.observation, observation))
        .then(|| {
            self.diagnostic
                .as_ref()
                .filter(|d| {
                    d.diagnostic.source != hf_domain::stream_observation::DiagnosticSource::Stderr
                        || self.stderr_scanner.diagnostic() == Some(*d)
                })
                .cloned()
        })
        .flatten()
    }
}
pub(super) fn quota_projection<'a>(
    backend: hf_domain::launch_options::LaunchBackend,
    diagnostic: Option<&'a CapturedQuotaDiagnostic>,
    evidence: &'a LifecycleEvidence,
    observation: &'a ExecutionObservation,
    proof: &SettlementAttestation,
) -> Option<CanonicalQuotaTerminalProjection<'a>> {
    diagnostic.map(|diagnostic| CanonicalQuotaTerminalProjection {
        policy: super::launch_backend::stream_policy(backend),
        diagnostic,
        settlement: QuotaSettlementFacts {
            previous: &evidence.observation,
            final_observation: observation,
            stdout_end: proof.stdout_end,
            stderr_end: proof.stderr_end,
        },
    })
}
pub(super) fn clean_diagnostic_observation(
    previous: &ExecutionObservation,
    next: &ExecutionObservation,
) -> bool {
    !previous.capture_known_loss
        && !previous.observation_gap
        && !next.capture_known_loss
        && !next.observation_gap
        && next.drained
        && next.input_closed
}

impl Runtime {
    pub(super) fn selected_status(
        &self,
        diagnostic: Option<&CapturedQuotaDiagnostic>,
        cap: Option<&CapturedTurnCap>,
        observation: &ExecutionObservation,
        cancelled: bool,
        code: i64,
    ) -> Result<&'static str, super::Error> {
        let super::agent_stream::AgentStream::Codex(stream) = &self.stream else {
            return super::terminal_turn_cap::selected_status(
                diagnostic,
                cap,
                observation,
                cancelled,
                code,
            );
        };
        stream.status(
            observation.exit,
            cancelled,
            observation.capture_known_loss,
            self.stderr_scanner.status_diagnostic(),
        )
    }
}
