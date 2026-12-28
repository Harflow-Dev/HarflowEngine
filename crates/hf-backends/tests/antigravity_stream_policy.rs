#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::backend_stream::BackendStreamPolicy;
use hf_backends::antigravity::AntigravityStreamPolicy;
use hf_domain::stream_observation::{
    DiagnosticSource, ExitObservation, FailureDiagnostic, FinishedTurn, ResultClass,
    StreamAccumulator, StreamRecord, TerminalResult, TerminalStatus, TurnRecord,
};

#[test]
fn classification_truth_table() {
    for mask in 0_u8..64 {
        let set = |bit: u8| mask & (1_u8 << bit) != 0;
        let facts = StreamAccumulator {
            result_count: u64::from(set(0)),
            turn_open: set(1),
            background_abandoned: set(2),
            is_error: Some(set(3)),
            error_result_seen: set(4),
            failure_diagnostic: set(5).then_some(FailureDiagnostic {
                category: "quota",
                reason: "exhausted",
                source: DiagnosticSource::Stderr,
                reset_at: None,
            }),
            ..StreamAccumulator::default()
        };
        for (exit, viable) in [
            (ExitObservation::Code(0), true),
            (ExitObservation::Unobserved, true),
            (ExitObservation::Code(1), false),
            (ExitObservation::Signal(9), false),
        ] {
            let expected = if mask == 1 && viable {
                TerminalStatus::Completed
            } else {
                TerminalStatus::Failed
            };
            assert_eq!(
                AntigravityStreamPolicy.classify(&facts, exit),
                expected,
                "{mask:#08b} {exit:?}"
            );
            assert_eq!(
                AntigravityStreamPolicy.continuation_reason(&facts, exit),
                None
            );
        }
    }
}

#[test]
fn stream_fault_overrides_a_successful_terminal() {
    let mut facts = StreamAccumulator::default();
    facts.apply(StreamRecord::Turn(TurnRecord::Finished(FinishedTurn {
        terminal: TerminalResult {
            subtype: "SUCCESS".into(),
            is_error: false,
            class: ResultClass::Success,
        },
        answer: Some("answer".into()),
        num_turns: None,
        usage: None,
    })));
    let exit = ExitObservation::Code(0);
    assert_eq!(
        AntigravityStreamPolicy.classify(&facts, exit),
        TerminalStatus::Completed
    );
    facts.apply(StreamRecord::RunFailed {
        subtype: "malformed_stream".into(),
    });
    assert_eq!(
        AntigravityStreamPolicy.classify(&facts, exit),
        TerminalStatus::Failed
    );
    assert_eq!(
        AntigravityStreamPolicy.continuation_reason(&facts, exit),
        None
    );
}
