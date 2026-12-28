//! Evidence: HarflowMCP 3ce4b9d backends/antigravity.py.
use hf_application::backend_stream::BackendStreamPolicy;
use hf_domain::stream_observation::{ExitObservation, StreamAccumulator, TerminalStatus};

pub struct AntigravityStreamPolicy;

impl BackendStreamPolicy for AntigravityStreamPolicy {
    fn classify(&self, acc: &StreamAccumulator, exit: ExitObservation) -> TerminalStatus {
        if acc.failure_diagnostic.is_none()
            && acc.is_error != Some(true)
            && !acc.error_result_seen
            && matches!(exit, ExitObservation::Code(0) | ExitObservation::Unobserved)
            && acc.result_count > 0
            && !acc.turn_open
            && !acc.background_abandoned
        {
            TerminalStatus::Completed
        } else {
            TerminalStatus::Failed
        }
    }

    fn continuation_reason(
        &self,
        _acc: &StreamAccumulator,
        _exit: ExitObservation,
    ) -> Option<&'static str> {
        None
    }
}
