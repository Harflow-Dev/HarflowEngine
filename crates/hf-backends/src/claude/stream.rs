//! Claude stream classification. Evidence: HarflowMCP 3ce4b9d backends/claude.py:1626-1673.
use hf_application::backend_stream::BackendStreamPolicy;
use hf_domain::stream_observation::{
    ExitObservation, ResultClass, StreamAccumulator, TerminalStatus,
};

pub struct ClaudeStreamPolicy;

impl BackendStreamPolicy for ClaudeStreamPolicy {
    fn classify(&self, acc: &StreamAccumulator, exit: ExitObservation) -> TerminalStatus {
        let Some(terminal) = acc.terminal.as_ref() else {
            return TerminalStatus::Failed;
        };
        if acc.failure_diagnostic.is_some() || acc.background_abandoned {
            return TerminalStatus::Failed;
        }
        if terminal.class == ResultClass::TurnCap {
            return TerminalStatus::TimedOut;
        }
        if acc.is_error == Some(true) || terminal.is_error || terminal.class != ResultClass::Success
        {
            return TerminalStatus::Failed;
        }
        if acc.turn_open {
            return TerminalStatus::Failed;
        }
        match exit {
            ExitObservation::Unobserved if !acc.background_open.is_empty() => {
                TerminalStatus::Failed
            }
            ExitObservation::Code(0) | ExitObservation::Unobserved => TerminalStatus::Completed,
            ExitObservation::Code(_) | ExitObservation::Signal(_) => TerminalStatus::Failed,
        }
    }
    fn continuation_reason(
        &self,
        acc: &StreamAccumulator,
        exit: ExitObservation,
    ) -> Option<&'static str> {
        let capped = acc
            .terminal
            .as_ref()
            .is_some_and(|t| t.class == ResultClass::TurnCap);
        (exit == ExitObservation::Code(0)
            && capped
            && acc.failure_diagnostic.is_none()
            && acc.denials.is_empty()
            && !acc.background_abandoned
            && acc.background_open.is_empty()
            && !acc.turn_open)
            .then_some("turn_cap")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hf_domain::stream_observation::{Denial, FailureDiagnostic, JsonText, TerminalResult};

    fn acc(class: ResultClass, is_error: bool) -> StreamAccumulator {
        let t = TerminalResult {
            subtype: "s".into(),
            is_error,
            class,
        };
        StreamAccumulator {
            is_error: Some(is_error),
            terminal: Some(t),
            ..StreamAccumulator::default()
        }
    }
    fn ok() -> StreamAccumulator {
        acc(ResultClass::Success, false)
    }
    fn diag() -> FailureDiagnostic {
        FailureDiagnostic {
            category: "c",
            reason: "r",
            source: hf_domain::stream_observation::DiagnosticSource::Stderr,
            reset_at: None,
        }
    }
    fn classify(a: &StreamAccumulator, exit: ExitObservation) -> TerminalStatus {
        ClaudeStreamPolicy.classify(a, exit)
    }
    fn reason(a: &StreamAccumulator, exit: ExitObservation) -> Option<&'static str> {
        ClaudeStreamPolicy.continuation_reason(a, exit)
    }

    #[test]
    fn no_terminal_is_failed() {
        let a = StreamAccumulator::default();
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Failed
        );
    }
    #[test]
    fn diagnostic_and_abandoned_background_fail() {
        let mut a = ok();
        a.failure_diagnostic = Some(diag());
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Failed
        );
        let mut a = ok();
        a.background_abandoned = true;
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Failed
        );
    }
    #[test]
    fn turn_cap_times_out_regardless_of_exit() {
        let a = acc(ResultClass::TurnCap, false);
        for exit in [
            ExitObservation::Code(0),
            ExitObservation::Code(1),
            ExitObservation::Signal(9),
            ExitObservation::Unobserved,
        ] {
            assert_eq!(classify(&a, exit), TerminalStatus::TimedOut);
        }
    }
    #[test]
    fn diagnostic_beats_turn_cap() {
        let mut a = acc(ResultClass::TurnCap, false);
        a.failure_diagnostic = Some(diag());
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Failed
        );
    }
    #[test]
    fn error_results_fail() {
        let a = acc(ResultClass::Error, true);
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Failed
        );
        let mut a = ok();
        a.is_error = Some(true);
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Failed
        );
        let a = acc(ResultClass::Success, true);
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Failed
        );
    }
    #[test]
    fn open_turn_fails() {
        let mut a = ok();
        a.turn_open = true;
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Failed
        );
    }
    #[test]
    fn unobserved_exit_depends_on_open_background() {
        let mut a = ok();
        assert_eq!(
            classify(&a, ExitObservation::Unobserved),
            TerminalStatus::Completed
        );
        a.background_open.insert("bg".into());
        assert_eq!(
            classify(&a, ExitObservation::Unobserved),
            TerminalStatus::Failed
        );
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Completed
        );
    }
    #[test]
    fn exit_codes_and_signals() {
        let a = ok();
        assert_eq!(
            classify(&a, ExitObservation::Code(0)),
            TerminalStatus::Completed
        );
        assert_eq!(
            classify(&a, ExitObservation::Code(1)),
            TerminalStatus::Failed
        );
        assert_eq!(
            classify(&a, ExitObservation::Signal(15)),
            TerminalStatus::Failed
        );
    }

    #[test]
    fn continuation_only_for_clean_turn_cap_exit_zero() {
        let capped = acc(ResultClass::TurnCap, false);
        assert_eq!(reason(&capped, ExitObservation::Code(0)), Some("turn_cap"));
        for exit in [
            ExitObservation::Code(1),
            ExitObservation::Signal(9),
            ExitObservation::Unobserved,
        ] {
            assert_eq!(reason(&capped, exit), None);
        }
        assert_eq!(reason(&ok(), ExitObservation::Code(0)), None);
        assert_eq!(
            reason(&StreamAccumulator::default(), ExitObservation::Code(0)),
            None
        );
    }
    #[test]
    fn continuation_blocked_by_other_open_or_failed_state() {
        let base = || acc(ResultClass::TurnCap, false);
        let mut a = base();
        a.failure_diagnostic = Some(diag());
        assert_eq!(reason(&a, ExitObservation::Code(0)), None);
        let mut a = base();
        a.denials.push(Denial {
            tool_use_id: None,
            body: JsonText("{}".into()),
        });
        assert_eq!(reason(&a, ExitObservation::Code(0)), None);
        let mut a = base();
        a.background_abandoned = true;
        assert_eq!(reason(&a, ExitObservation::Code(0)), None);
        let mut a = base();
        a.background_open.insert("bg".into());
        assert_eq!(reason(&a, ExitObservation::Code(0)), None);
        let mut a = base();
        a.turn_open = true;
        assert_eq!(reason(&a, ExitObservation::Code(0)), None);
    }
}
