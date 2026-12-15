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
            && self.stream.background.is_none()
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
    diagnostic: Option<&'a CapturedQuotaDiagnostic>,
    evidence: &'a LifecycleEvidence,
    observation: &'a ExecutionObservation,
    proof: &SettlementAttestation,
) -> Option<CanonicalQuotaTerminalProjection<'a>> {
    diagnostic.map(|diagnostic| CanonicalQuotaTerminalProjection {
        policy: &hf_backends::claude::ClaudeStreamPolicy,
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
