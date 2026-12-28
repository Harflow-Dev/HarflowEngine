//! Programmatic stream settlement from HarflowMCP backends/vibe.py.
use hf_application::backend_stream::BackendStreamPolicy;
use hf_domain::stream_observation::{ExitObservation, StreamAccumulator, TerminalStatus};

pub struct VibeStreamPolicy;

impl BackendStreamPolicy for VibeStreamPolicy {
    fn classify(&self, acc: &StreamAccumulator, exit: ExitObservation) -> TerminalStatus {
        if acc.failure_diagnostic.is_none()
            && acc.is_error != Some(true)
            && exit == ExitObservation::Code(0)
            && acc.turn.limit.is_none()
            && (acc.saw_final_message || acc.turn.refusal.is_some())
        {
            TerminalStatus::Completed
        } else {
            TerminalStatus::Failed
        }
    }

    fn continuation_reason(
        &self,
        acc: &StreamAccumulator,
        exit: ExitObservation,
    ) -> Option<&'static str> {
        let stopped_at_cap = match exit {
            ExitObservation::Code(1) => acc.turn.limit.as_ref().is_some_and(|limit| limit.turn_cap),
            // Departs from HarflowMCP by owner decision (docs/migration-receipts/P24b.md).
            ExitObservation::Code(3) => acc.turn.stopped_at_turn_limit,
            _ => false,
        };
        (stopped_at_cap
            && acc.is_error != Some(true)
            && !acc.error_result_seen
            && acc.failure_diagnostic.is_none()
            && acc.denials.is_empty())
        .then_some("turn_cap")
    }
}
