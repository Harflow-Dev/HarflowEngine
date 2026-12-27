//! Codex exec classification. Evidence: HarflowMCP 3ce4b9d backends/codex.py:1568-1595.
use hf_application::backend_stream::BackendStreamPolicy;
use hf_domain::stream_observation::{ExitObservation, StreamAccumulator, TerminalStatus};

pub struct CodexStreamPolicy;

impl BackendStreamPolicy for CodexStreamPolicy {
    fn classify(&self, acc: &StreamAccumulator, exit: ExitObservation) -> TerminalStatus {
        if acc.failure_diagnostic.is_some()
            || acc.is_error == Some(true)
            || exit != ExitObservation::Code(0)
            || !acc.saw_final_message
        {
            TerminalStatus::Failed
        } else {
            TerminalStatus::Completed
        }
    }
}
