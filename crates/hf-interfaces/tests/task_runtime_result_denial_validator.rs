#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Validate the ordinary denial projection against its committed observation.
use hf_application::{
    task_lifecycle::InitialProjectionFacts, task_runtime::TerminalProjectionFacts,
};
use hf_domain::task_read::TaskId;
use hf_interfaces::task_runtime::{
    ResultDenialReport, task_finished_with_denials, terminal_projection_with_denials,
};
fn task() -> TaskId {
    TaskId::new("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into()).unwrap()
}
fn facts<'a>(task: &'a TaskId, title: &'a str) -> TerminalProjectionFacts<'a> {
    TerminalProjectionFacts {
        initial: InitialProjectionFacts {
            task,
            backend: "claude",
            repo_path: "/workspace/repo",
            session_id: Some("123e4567-e89b-42d3-a456-426614174000"),
            status: "completed",
            started_at: "2026-01-10T10:00:00+00:00",
            title: Some(title),
            model: None,
            continuation_of: None,
            chain_root: None,
        },
        exit_code: 0,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    }
}
fn report() -> ResultDenialReport {
    ResultDenialReport::from_result_line(
        br#"{"type":"result","subtype":"success","is_error":false,"permission_denials":[{"tool_use_id":"id","tool_name":"Read"}]}"#,
        None,
    ).unwrap()
}

fn evidence() -> (
    hf_domain::task_lifecycle::LifecycleEvidence,
    hf_domain::task_lifecycle::ExecutionObservation,
    hf_domain::task_lifecycle::ResultWitness,
) {
    use hf_domain::{
        ownership::{Digest, Id, Phase, PreparedRequest, Snapshot},
        process::ProcessExit,
        task_lifecycle::{
            ExecutionObservation, LifecycleBinding, LifecycleEvidence, ResultWitness,
        },
    };
    let id = |s: &str| Id::new(s.repeat(32)).unwrap();
    let binding = LifecycleBinding {
        task: task(),
        operation: id("1"),
        attempt: id("2"),
        generation: id("3"),
    };
    let witness = ResultWitness {
        turn: binding.attempt.clone(),
        digest: Digest::new("a".repeat(64)).unwrap(),
        source_end: 10,
        success: true,
    };
    let request = PreparedRequest {
        operation: binding.operation.clone(),
        session: id("4"),
        reservation: id("5"),
        attempt: binding.attempt.clone(),
        generation: binding.generation.clone(),
        digest: Digest::new("b".repeat(64)).unwrap(),
        payload: Vec::new(),
    };
    let previous = ExecutionObservation {
        stdout_end: 10,
        result: Some(witness.clone()),
        ..ExecutionObservation::default()
    };
    let evidence = LifecycleEvidence {
        binding,
        revision: 1,
        ownership: Snapshot {
            request,
            phase: Phase::SpawnObserved,
            revision: 1,
            cancelled: false,
            owner: None,
            child: None,
        },
        cancel: None,
        observation: previous.clone(),
    };
    let final_observation = ExecutionObservation {
        exit: ProcessExit::Code(0),
        drained: true,
        input_closed: true,
        ..previous
    };
    (evidence, final_observation, witness)
}

#[test]
fn validator_requires_exact_clean_completed_observation_and_canonical_bytes() {
    use hf_application::task_runtime::TerminalProjectionValidator;
    use hf_domain::{
        ownership::Id,
        process::ProcessExit,
        task_lifecycle::{ExecutionObservation, LifecycleEvidence},
    };
    use hf_interfaces::task_runtime::CanonicalTerminalDenialProjection;

    let task = task();
    let facts = facts(&task, "title");
    let (evidence, final_observation, witness) = evidence();
    let report = report();
    let (header, status) = terminal_projection_with_denials(&facts, None, &report).unwrap();
    let event = task_finished_with_denials(&facts, 7, &final_observation, &report).unwrap();
    let check = |evidence: &LifecycleEvidence,
                 next: &ExecutionObservation,
                 h: &[u8],
                 s: &[u8],
                 e: &[u8]| {
        CanonicalTerminalDenialProjection {
            summary: None,
            result: &witness,
            report: &report,
            final_observation: next,
        }
        .validate(evidence, &facts, h, s, e, 7)
    };
    assert!(check(&evidence, &final_observation, &header, &status, &event).is_ok());
    for field in 0..3 {
        let mut tampered = [header.clone(), status.clone(), event.clone()];
        tampered[field].push(b' ');
        assert!(
            check(
                &evidence,
                &final_observation,
                &tampered[0],
                &tampered[1],
                &tampered[2]
            )
            .is_err()
        );
    }
    let mut gap = evidence.clone();
    gap.observation.observation_gap = true;
    let mut gap_next = final_observation.clone();
    gap_next.observation_gap = true;
    assert!(check(&gap, &gap_next, &header, &status, &event).is_err());
    let mut loss = evidence.clone();
    loss.observation.capture_known_loss = true;
    let mut loss_next = final_observation.clone();
    loss_next.capture_known_loss = true;
    assert!(check(&loss, &loss_next, &header, &status, &event).is_err());
    let mut wrong = evidence.clone();
    wrong.observation.result.as_mut().unwrap().turn = Id::new("6".repeat(32)).unwrap();
    assert!(check(&wrong, &final_observation, &header, &status, &event).is_err());
    let mut wrong_exit = final_observation.clone();
    wrong_exit.exit = ProcessExit::Code(1);
    assert!(check(&evidence, &wrong_exit, &header, &status, &event).is_err());
}
