use super::{initial, task_id};
use hf_application::{
    backend_stream::BackendStreamPolicy,
    task_runtime::{TerminalProjectionFacts, TerminalProjectionValidator},
};
use hf_domain::{
    ownership::{Digest, Id, Phase, PreparedRequest, Snapshot},
    process::ProcessExit,
    stream_observation::{
        ExitObservation, ResultClass, StreamAccumulator, TerminalResult, TerminalStatus,
    },
    task_lifecycle::{ExecutionObservation, LifecycleBinding, LifecycleEvidence, ResultWitness},
};
#[path = "turn_cap_contracts/guards.rs"]
mod guards;
#[path = "turn_cap_contracts/wire.rs"]
mod wire;

use hf_interfaces::task_runtime::{
    CanonicalTurnCapTerminalProjection, CapturedTurnCap, TurnCapSettlementFacts, root_turn_cap,
    task_finished_observed, terminal_projection, terminal_projection_with_turn_cap,
};

struct Policy;
impl BackendStreamPolicy for Policy {
    fn classify(&self, acc: &StreamAccumulator, exit: ExitObservation) -> TerminalStatus {
        if acc
            .terminal
            .as_ref()
            .is_some_and(|result| result.class == ResultClass::TurnCap)
        {
            TerminalStatus::TimedOut
        } else if matches!(exit, ExitObservation::Code(0)) {
            TerminalStatus::Completed
        } else {
            TerminalStatus::Failed
        }
    }
}

fn cap(is_error: bool) -> &'static [u8] {
    let fixture = if is_error {
        include_str!("../fixtures/claude_stream_synthetic/max_turns/stdout.jsonl")
    } else {
        include_str!("../fixtures/claude_stream_synthetic/max_turns_not_error/stdout.jsonl")
    };
    fixture
        .split_inclusive('\n')
        .next_back()
        .unwrap()
        .as_bytes()
}

#[test]
fn only_strict_root_turn_cap_results_are_attested() {
    for is_error in [false, true] {
        let terminal = root_turn_cap(cap(is_error)).unwrap();
        assert_eq!(terminal.subtype, "error_max_turns");
        assert_eq!(terminal.class, ResultClass::TurnCap);
        assert_eq!(terminal.is_error, is_error);
    }
    for line in [
        &br#"{"type":"result","subtype":"error_max_turns","session_id":"s"}"#[..],
        &br#"{"type":"result","subtype":"error_max_turns","is_error":false,"parent_tool_use_id":"nested"}"#[..],
        &br#"{"type":"result","subtype":"error_max_turns","is_error":"false"}"#[..],
        &br#"{"type":"result","subtype":"error_max_turns","is_error":false"#[..],
    ] {
        assert!(root_turn_cap(line).is_none());
    }
}

fn evidence(
    task: &hf_domain::task_read::TaskId,
    observation: ExecutionObservation,
) -> LifecycleEvidence {
    let operation = Id::new("1".repeat(32)).unwrap();
    let attempt = Id::new("2".repeat(32)).unwrap();
    let generation = Id::new("3".repeat(32)).unwrap();
    LifecycleEvidence {
        binding: LifecycleBinding {
            task: task.clone(),
            operation: operation.clone(),
            attempt: attempt.clone(),
            generation: generation.clone(),
        },
        revision: 1,
        ownership: Snapshot {
            request: PreparedRequest {
                operation,
                session: Id::new("4".repeat(32)).unwrap(),
                reservation: Id::new("5".repeat(32)).unwrap(),
                attempt,
                generation,
                digest: Digest::new("a".repeat(64)).unwrap(),
                payload: Vec::new(),
            },
            phase: Phase::SpawnObserved,
            revision: 1,
            cancelled: false,
            owner: None,
            child: None,
        },
        cancel: None,
        observation,
    }
}

pub(super) struct TurnCapFixture {
    pub(super) task: hf_domain::task_read::TaskId,
    pub(super) previous: ExecutionObservation,
    pub(super) final_observation: ExecutionObservation,
    pub(super) committed: LifecycleEvidence,
    pub(super) cap: CapturedTurnCap,
}

pub(super) fn fixture() -> TurnCapFixture {
    let task = task_id();
    let previous = ExecutionObservation {
        result: Some(ResultWitness {
            turn: Id::new("2".repeat(32)).unwrap(),
            digest: Digest::new("b".repeat(64)).unwrap(),
            source_end: 90,
            success: false,
        }),
        stdout_end: 90,
        stderr_end: 7,
        ..ExecutionObservation::default()
    };
    let final_observation = ExecutionObservation {
        exit: ProcessExit::Code(0),
        drained: true,
        input_closed: true,
        ..previous.clone()
    };
    let committed = evidence(&task, previous.clone());
    let cap = CapturedTurnCap {
        terminal: TerminalResult {
            subtype: "error_max_turns".into(),
            is_error: false,
            class: ResultClass::TurnCap,
        },
        result: previous.result.clone().unwrap(),
        start: 20,
    };
    TurnCapFixture {
        task,
        previous,
        final_observation,
        committed,
        cap,
    }
}

#[test]
fn timed_out_requires_bound_unsuccessful_turn_cap_attestation() {
    let fixture = fixture();
    let TurnCapFixture {
        task,
        previous,
        final_observation,
        committed,
        cap,
    } = &fixture;
    let policy = Policy;
    guards::assert_turn_cap_policy(&policy, cap);

    let facts = TerminalProjectionFacts {
        initial: initial(task, "timed_out"),
        exit_code: 0,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    };
    assert!(
        terminal_projection(&facts).is_err(),
        "generic projection keeps its status allowlist"
    );
    let (header, status) = terminal_projection_with_turn_cap(&facts, cap).unwrap();
    let event = task_finished_observed(&facts, 7, final_observation).unwrap();
    let baseline = TerminalProjectionFacts {
        initial: initial(task, "failed"),
        ..facts
    };
    let (baseline_header, _) = terminal_projection(&baseline).unwrap();
    wire::assert_turn_cap_wire_shape(&header, &status, &event, task, &baseline_header);
    let settlement = || TurnCapSettlementFacts {
        previous,
        final_observation,
        stdout_end: 90,
        stderr_end: 7,
    };
    let validator = CanonicalTurnCapTerminalProjection {
        policy: &policy,
        cap,
        settlement: settlement(),
    };
    assert_eq!(
        validator.validate(committed, &facts, &header, &status, &event, 7),
        Ok(())
    );
    assert!(
        String::from_utf8(event.clone())
            .unwrap()
            .contains("task_finished")
    );

    guards::assert_rejections(&fixture, &policy, &facts, &header, &status, &event);
}
