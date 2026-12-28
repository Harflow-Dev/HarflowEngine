//! Narrow ordinary-settlement selection for the admitted immutable root turn cap.
use super::{writer_finish::TerminalMode, writer_service::Runtime};
use hf_domain::task_lifecycle::{ExecutionObservation, LifecycleEvidence};
use hf_interfaces::task_runtime::*;
impl Runtime {
    pub(super) fn final_turn_cap(
        &self,
        evidence: &LifecycleEvidence,
        observation: &ExecutionObservation,
        mode: TerminalMode,
    ) -> Option<CapturedTurnCap> {
        if mode != TerminalMode::Ordinary
            || self.stream.background()
            || self.diagnostic.is_some()
            || evidence.cancel.is_some()
        {
            return None;
        }
        let cap = self.stream.claude()?.turn_cap.as_ref()?;
        if !super::terminal_diagnostic::clean_diagnostic_observation(
            &evidence.observation,
            observation,
        ) || evidence.observation.result.as_ref() != Some(&cap.result)
            || observation.result.as_ref() != Some(&cap.result)
        {
            return None;
        }
        Some(cap.clone())
    }
}

pub(super) fn selected_status(
    diagnostic: Option<&CapturedQuotaDiagnostic>,
    cap: Option<&CapturedTurnCap>,
    observation: &ExecutionObservation,
    cancelled: bool,
    code: i64,
) -> Result<&'static str, super::Error> {
    let policy = &hf_backends::claude::ClaudeStreamPolicy;
    match (diagnostic, cap) {
        (Some(d), _) => quota_terminal_status("claude", policy, d, observation.exit)
            .map_err(|_| super::Error::Refused),
        (_, Some(cap)) => turn_cap_terminal_status(policy, cap, observation.exit)
            .map_err(|_| super::Error::Refused),
        _ => Ok(super::writer_finish::terminal_status(
            code,
            observation,
            cancelled,
        )),
    }
}
pub(super) fn projection<'a>(
    cap: Option<&'a CapturedTurnCap>,
    evidence: &'a LifecycleEvidence,
    observation: &'a ExecutionObservation,
    proof: &hf_domain::task_runtime::SettlementAttestation,
) -> Option<CanonicalTurnCapTerminalProjection<'a>> {
    cap.map(|cap| CanonicalTurnCapTerminalProjection {
        policy: &hf_backends::claude::ClaudeStreamPolicy,
        cap,
        settlement: TurnCapSettlementFacts {
            previous: &evidence.observation,
            final_observation: observation,
            stdout_end: proof.stdout_end,
            stderr_end: proof.stderr_end,
        },
    })
}
