use super::{Policy, TurnCapFixture, evidence, initial};
use hf_application::task_runtime::{TerminalProjectionFacts, TerminalProjectionValidator};
use hf_domain::{
    ownership::{Digest, Id},
    process::ProcessExit,
    stream_observation::{ResultClass, TerminalResult},
    task_lifecycle::{ExecutionObservation, ResultWitness},
};
use hf_interfaces::task_runtime::{
    CanonicalTerminalProjection, CanonicalTurnCapTerminalProjection, CapturedTurnCap,
    TurnCapSettlementFacts, terminal_projection_with_turn_cap, turn_cap_terminal_status,
};

fn projection_validator<'a>(
    policy: &'a Policy,
    cap: &'a CapturedTurnCap,
    previous: &'a ExecutionObservation,
    final_observation: &'a ExecutionObservation,
) -> CanonicalTurnCapTerminalProjection<'a> {
    CanonicalTurnCapTerminalProjection {
        policy,
        cap,
        settlement: TurnCapSettlementFacts {
            previous,
            final_observation,
            stdout_end: 90,
            stderr_end: 7,
        },
    }
}

pub(super) fn assert_rejections(
    fixture: &TurnCapFixture,
    policy: &Policy,
    facts: &TerminalProjectionFacts<'_>,
    header: &[u8],
    status: &[u8],
    event: &[u8],
) {
    reject_projection_mutations(fixture, policy, facts, header, status, event);
    reject_missing_or_successful_witness(fixture, policy, facts, header, status, event);
    reject_cancel_gap_loss(fixture, policy, facts, header, status, event);
    reject_endpoint_attempt_projection(fixture, policy, facts, header, status, event);
}

pub(super) fn assert_turn_cap_policy(policy: &Policy, cap: &CapturedTurnCap) {
    for exit in [
        ProcessExit::Code(0),
        ProcessExit::Code(9),
        ProcessExit::Signal(9),
    ] {
        assert_eq!(turn_cap_terminal_status(policy, cap, exit), Ok("timed_out"));
    }
    let successful = CapturedTurnCap {
        result: ResultWitness {
            success: true,
            ..cap.result.clone()
        },
        ..cap.clone()
    };
    assert!(turn_cap_terminal_status(policy, &successful, ProcessExit::Code(0)).is_err());
    let ordinary = CapturedTurnCap {
        terminal: TerminalResult {
            subtype: "error_during_turn".into(),
            is_error: true,
            class: ResultClass::Error,
        },
        ..cap.clone()
    };
    assert!(turn_cap_terminal_status(policy, &ordinary, ProcessExit::Code(1)).is_err());
}

fn reject_projection_mutations(
    fixture: &TurnCapFixture,
    policy: &Policy,
    facts: &TerminalProjectionFacts<'_>,
    header: &[u8],
    status: &[u8],
    event: &[u8],
) {
    let TurnCapFixture {
        task,
        previous,
        final_observation,
        committed,
        cap,
    } = fixture;
    let mut altered = status.to_vec();
    altered[0] ^= 1;
    assert!(
        projection_validator(policy, cap, previous, final_observation)
            .validate(committed, facts, header, &altered, event, 7)
            .is_err()
    );
    let mut altered_event = event.to_vec();
    altered_event[0] ^= 1;
    assert!(
        projection_validator(policy, cap, previous, final_observation)
            .validate(committed, facts, header, status, &altered_event, 7)
            .is_err()
    );
    let wrong_span = CapturedTurnCap {
        start: 90,
        ..cap.clone()
    };
    assert!(
        projection_validator(policy, &wrong_span, previous, final_observation)
            .validate(committed, facts, header, status, event, 7)
            .is_err()
    );
    let wrong_digest = CapturedTurnCap {
        result: ResultWitness {
            digest: Digest::new("c".repeat(64)).unwrap(),
            ..cap.result.clone()
        },
        ..cap.clone()
    };
    assert!(
        projection_validator(policy, &wrong_digest, previous, final_observation)
            .validate(committed, facts, header, status, event, 7)
            .is_err()
    );
    let successful = CapturedTurnCap {
        result: ResultWitness {
            success: true,
            ..cap.result.clone()
        },
        ..cap.clone()
    };
    assert!(terminal_projection_with_turn_cap(facts, &successful).is_err());
    let failed_facts = TerminalProjectionFacts {
        initial: initial(task, "failed"),
        exit_code: 0,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    assert!(terminal_projection_with_turn_cap(&failed_facts, cap).is_err());
}

fn reject_cancel_gap_loss(
    fixture: &TurnCapFixture,
    policy: &Policy,
    facts: &TerminalProjectionFacts<'_>,
    header: &[u8],
    status: &[u8],
    event: &[u8],
) {
    let TurnCapFixture {
        previous,
        final_observation,
        committed,
        cap,
        ..
    } = fixture;
    let mut cancelled = committed.clone();
    cancelled.cancel = Some(hf_domain::task_lifecycle::CancelIntent {
        sequence: 1,
        reason: "user_requested".into(),
        accepted_at: "2026-01-10T10:01:00+00:00".into(),
    });
    assert!(
        projection_validator(policy, cap, previous, final_observation)
            .validate(&cancelled, facts, header, status, event, 7)
            .is_err()
    );
    for observation in [
        ExecutionObservation {
            observation_gap: true,
            ..previous.clone()
        },
        ExecutionObservation {
            capture_known_loss: true,
            ..previous.clone()
        },
    ] {
        let candidate = evidence(&committed.binding.task, observation.clone());
        let final_candidate = ExecutionObservation {
            observation_gap: observation.observation_gap,
            capture_known_loss: observation.capture_known_loss,
            ..final_observation.clone()
        };
        assert!(
            projection_validator(policy, cap, &observation, &final_candidate)
                .validate(&candidate, facts, header, status, event, 7)
                .is_err()
        );
    }
}

fn reject_endpoint_attempt_projection(
    fixture: &TurnCapFixture,
    policy: &Policy,
    facts: &TerminalProjectionFacts<'_>,
    header: &[u8],
    status: &[u8],
    event: &[u8],
) {
    let TurnCapFixture {
        previous,
        final_observation,
        committed,
        cap,
        ..
    } = fixture;
    let endpoint_mismatch = CanonicalTurnCapTerminalProjection {
        policy,
        cap,
        settlement: TurnCapSettlementFacts {
            previous,
            final_observation,
            stdout_end: 91,
            stderr_end: 7,
        },
    };
    assert!(
        endpoint_mismatch
            .validate(committed, facts, header, status, event, 7)
            .is_err()
    );
    let wrong_attempt = CapturedTurnCap {
        result: ResultWitness {
            turn: Id::new("9".repeat(32)).unwrap(),
            ..cap.result.clone()
        },
        ..cap.clone()
    };
    let wrong_previous = ExecutionObservation {
        result: Some(wrong_attempt.result.clone()),
        ..previous.clone()
    };
    let wrong_final = ExecutionObservation {
        result: Some(wrong_attempt.result.clone()),
        ..final_observation.clone()
    };
    let wrong_evidence = evidence(&committed.binding.task, wrong_previous.clone());
    let wrong_attempt_validator = CanonicalTurnCapTerminalProjection {
        policy,
        cap: &wrong_attempt,
        settlement: TurnCapSettlementFacts {
            previous: &wrong_previous,
            final_observation: &wrong_final,
            stdout_end: 90,
            stderr_end: 7,
        },
    };
    assert!(
        wrong_attempt_validator
            .validate(&wrong_evidence, facts, header, status, event, 7)
            .is_err()
    );
    let mut changed_header = header.to_vec();
    changed_header[0] ^= 1;
    assert!(
        projection_validator(policy, cap, previous, final_observation)
            .validate(committed, facts, &changed_header, status, event, 7)
            .is_err()
    );
    let changed_exit = TerminalProjectionFacts {
        initial: facts.initial,
        exit_code: 17,
        finished_at: facts.finished_at,
        output_drained: true,
        launch_metadata: None,
    };
    assert!(
        projection_validator(policy, cap, previous, final_observation)
            .validate(committed, &changed_exit, header, status, event, 7)
            .is_err()
    );
}

fn reject_missing_or_successful_witness(
    fixture: &TurnCapFixture,
    policy: &Policy,
    facts: &TerminalProjectionFacts<'_>,
    header: &[u8],
    status: &[u8],
    event: &[u8],
) {
    let TurnCapFixture {
        task,
        previous,
        final_observation,
        committed,
        cap,
    } = fixture;
    let missing = ExecutionObservation {
        result: None,
        ..previous.clone()
    };
    let missing_evidence = evidence(task, missing.clone());
    let missing_validator = CanonicalTurnCapTerminalProjection {
        policy,
        cap,
        settlement: TurnCapSettlementFacts {
            previous: &missing,
            final_observation,
            stdout_end: 90,
            stderr_end: 7,
        },
    };
    assert!(
        missing_validator
            .validate(&missing_evidence, facts, header, status, event, 7)
            .is_err()
    );
    let successful_observation = ExecutionObservation {
        result: Some(ResultWitness {
            success: true,
            ..cap.result.clone()
        }),
        ..previous.clone()
    };
    let successful_evidence = evidence(task, successful_observation.clone());
    let successful_final = ExecutionObservation {
        result: successful_observation.result.clone(),
        ..final_observation.clone()
    };
    let successful_validator = CanonicalTurnCapTerminalProjection {
        policy,
        cap,
        settlement: TurnCapSettlementFacts {
            previous: &successful_observation,
            final_observation: &successful_final,
            stdout_end: 90,
            stderr_end: 7,
        },
    };
    assert!(
        successful_validator
            .validate(&successful_evidence, facts, header, status, event, 7)
            .is_err()
    );
    assert!(
        CanonicalTerminalProjection
            .validate(committed, facts, header, status, event, 7)
            .is_err()
    );
}
