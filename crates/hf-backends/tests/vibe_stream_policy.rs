#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::backend_stream::BackendStreamPolicy;
use hf_backends::vibe::VibeStreamPolicy;
use hf_domain::stream_observation::{
    Denial, DiagnosticSource, ExitObservation, FailureDiagnostic, JsonText, StreamAccumulator,
    StreamRecord, TerminalStatus, TurnFacts, TurnLimit, TurnRecord,
};

const EXITS: [ExitObservation; 5] = [
    ExitObservation::Code(0),
    ExitObservation::Code(1),
    ExitObservation::Code(3),
    ExitObservation::Signal(9),
    ExitObservation::Unobserved,
];

#[test]
fn classification_and_continuation_truth_table() {
    for answer in [false, true] {
        for refusal in [false, true] {
            for limit in [None, Some(false), Some(true)] {
                for is_error in [None, Some(false), Some(true)] {
                    for diagnostic in [false, true] {
                        for denial in [false, true] {
                            let mut facts =
                                facts(answer, refusal, limit, is_error, diagnostic, denial);
                            for stopped in [false, true] {
                                facts.turn.stopped_at_turn_limit = stopped;
                                check(&facts, answer || refusal, limit == Some(true));
                            }
                        }
                    }
                }
            }
        }
    }
}

fn facts(
    answer: bool,
    refusal: bool,
    limit: Option<bool>,
    is_error: Option<bool>,
    diagnostic: bool,
    denial: bool,
) -> StreamAccumulator {
    StreamAccumulator {
        saw_final_message: answer,
        turn: TurnFacts {
            refusal: refusal.then(|| "refused".to_owned()),
            limit: limit.map(|turn_cap| TurnLimit { turn_cap }),
            stopped_at_turn_limit: false,
        },
        is_error,
        failure_diagnostic: diagnostic.then_some(FailureDiagnostic {
            category: "provider_error",
            reason: "rejected",
            source: DiagnosticSource::Stderr,
            reset_at: None,
        }),
        denials: denial
            .then(|| Denial {
                tool_use_id: None,
                body: JsonText("{}".to_owned()),
            })
            .into_iter()
            .collect(),
        ..StreamAccumulator::default()
    }
}

fn check(facts: &StreamAccumulator, has_completion: bool, certified: bool) {
    let failed = facts.is_error == Some(true) || facts.failure_diagnostic.is_some();
    for exit in EXITS {
        let completed = !failed
            && facts.turn.limit.is_none()
            && has_completion
            && exit == ExitObservation::Code(0);
        assert_eq!(
            VibeStreamPolicy.classify(facts, exit),
            if completed {
                TerminalStatus::Completed
            } else {
                TerminalStatus::Failed
            },
            "{facts:?}, {exit:?}"
        );
        let cap_exit = match exit {
            ExitObservation::Code(1) => certified,
            ExitObservation::Code(3) => facts.turn.stopped_at_turn_limit,
            _ => false,
        };
        let continuing =
            cap_exit && !failed && !facts.error_result_seen && facts.denials.is_empty();
        assert_eq!(
            VibeStreamPolicy.continuation_reason(facts, exit),
            continuing.then_some("turn_cap"),
            "{facts:?}, {exit:?}"
        );
    }
}

#[test]
fn faults_override_an_answer_and_a_certified_limit() {
    for (answer, limit) in [(true, None), (false, Some(true))] {
        let mut facts = facts(answer, false, limit, None, false, false);
        check(&facts, answer, limit.is_some());
        facts.apply(StreamRecord::RunFailed {
            subtype: "malformed_stream".to_owned(),
        });
        assert_eq!(facts.is_error, Some(true));
        check(&facts, answer, limit.is_some());
        // stderr is still read after a stdout fault.
        facts.apply(StreamRecord::Turn(TurnRecord::StoppedAtTurnLimit));
        check(&facts, answer, limit.is_some());
    }
}

#[test]
fn a_recorded_error_result_blocks_continuation_even_without_a_diagnostic() {
    let mut facts = facts(false, false, Some(true), None, false, false);
    facts.turn.stopped_at_turn_limit = true;
    check(&facts, false, true);
    facts.error_result_seen = true;
    check(&facts, false, true);
}
