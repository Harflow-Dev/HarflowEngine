//! Backend-neutral stream seam: classification policy and terminal-status settlement.
//! Evidence: HarflowMCP 3ce4b9d tasks.py:5567-5574 and `_classify` (5852-5867).
use hf_domain::stream_observation::{
    ExitObservation, FailureDiagnostic, StreamAccumulator, StreamRecord, TerminalStatus,
};

/// A line the decoder could not accept as stream evidence; the run settles failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineFault {
    Malformed,
}
/// Per-task decoder of one backend's stdout and stderr into neutral records. Its private state is
/// staged: `commit` keeps the last line's effects, `rollback` discards them.
pub trait StreamDecoder {
    fn line(&mut self, bytes: &[u8]) -> Result<Vec<StreamRecord>, LineFault>;
    fn stderr_line(&self, line: &str) -> Option<FailureDiagnostic>;
    fn commit(&mut self);
    fn rollback(&mut self);
}
pub trait BackendStreamPolicy {
    fn classify(&self, acc: &StreamAccumulator, exit: ExitObservation) -> TerminalStatus;
    /// Why a continuation is still owed, if any; `None` when nothing is.
    fn continuation_reason(
        &self,
        _acc: &StreamAccumulator,
        _exit: ExitObservation,
    ) -> Option<&'static str> {
        None
    }
}
/// A cancel wins; a stream that stopped decoding is failed; otherwise the backend decides.
pub fn settle_status(
    policy: &dyn BackendStreamPolicy,
    acc: &StreamAccumulator,
    exit: ExitObservation,
    cancelled: bool,
    drain_failed: bool,
) -> TerminalStatus {
    if cancelled {
        TerminalStatus::Cancelled
    } else if drain_failed {
        TerminalStatus::Failed
    } else {
        policy.classify(acc, exit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(TerminalStatus);
    impl BackendStreamPolicy for Fixed {
        fn classify(&self, _: &StreamAccumulator, _: ExitObservation) -> TerminalStatus {
            self.0
        }
    }
    fn settle(cancelled: bool, drain_failed: bool) -> TerminalStatus {
        settle_status(
            &Fixed(TerminalStatus::Completed),
            &StreamAccumulator::default(),
            ExitObservation::Code(0),
            cancelled,
            drain_failed,
        )
    }

    #[test]
    fn cancel_wins_over_everything() {
        assert_eq!(settle(true, false), TerminalStatus::Cancelled);
        assert_eq!(settle(true, true), TerminalStatus::Cancelled);
    }
    #[test]
    fn drain_failure_is_failed() {
        assert_eq!(settle(false, true), TerminalStatus::Failed);
    }
    #[test]
    fn otherwise_policy_decides() {
        assert_eq!(settle(false, false), TerminalStatus::Completed);
        let status = settle_status(
            &Fixed(TerminalStatus::TimedOut),
            &StreamAccumulator::default(),
            ExitObservation::Unobserved,
            false,
            false,
        );
        assert_eq!(status, TerminalStatus::TimedOut);
    }
    #[test]
    fn default_continuation_reason_is_none() {
        let p = Fixed(TerminalStatus::Completed);
        assert_eq!(
            p.continuation_reason(&StreamAccumulator::default(), ExitObservation::Code(0)),
            None
        );
    }
}
