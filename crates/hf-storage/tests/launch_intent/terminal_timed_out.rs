use super::support::*;
use crate::fixture_support::{A, one, world};
use hf_application::{
    task_lifecycle::{CaptureAdmissionRefused, DurableCaptureAdmission, DurableCaptureRequest},
    task_runtime::{InvalidIntent, TerminalProjectionFacts, TerminalProjectionValidator},
};
use hf_domain::{
    process::ProcessExit,
    task_lifecycle::{
        CancelIntent, ExecutionObservation, LifecycleDelta, LifecycleEvidence, ResultWitness,
    },
};
use hf_storage::{Error, EventAppend};

struct Capture;
impl DurableCaptureAdmission for Capture {
    fn admit(&self, _: &DurableCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        Ok(())
    }
}

struct Projection;
impl TerminalProjectionValidator for Projection {
    fn validate(
        &self,
        _: &LifecycleEvidence,
        facts: &TerminalProjectionFacts<'_>,
        _: &[u8],
        _: &[u8],
        _: &[u8],
        event_seq: u64,
    ) -> Result<(), InvalidIntent> {
        if facts.output_drained && event_seq == 1 {
            Ok(())
        } else {
            Err(InvalidIntent)
        }
    }
}

fn observation(exit: i32, result: Option<bool>) -> ExecutionObservation {
    ExecutionObservation {
        result: result.map(|success| ResultWitness {
            turn: id(90),
            digest: digest(b"result"),
            source_end: 0,
            success,
        }),
        exit: ProcessExit::Code(exit),
        drained: true,
        input_closed: true,
        ..ExecutionObservation::default()
    }
}

/// Publishes a `timed_out` terminal for task `A`, optionally after a committed cancel.
fn publish_timed_out(
    world: &crate::fixture_support::World,
    spawned: &SpawnedTask,
    exit: i32,
    result: Option<bool>,
    cancelled: bool,
) -> Result<(), Error> {
    let mut task = task_for_spawn(A, &spawned.intent, &spawned.child);
    task.facts.status = "timed_out".into();
    task.facts.exit_code = Some(i64::from(exit));
    task.facts.finished_at = Some("2026-01-10T10:05:00+00:00".into());
    task.facts.finished_at_us = Some(1_768_039_500_000_000);
    task.facts.output_drained = true;
    task.header = b"{\"status\":\"timed_out\"}".to_vec();
    task.status = task.header.clone();
    let obs = observation(exit, result);
    let body = b"{\"kind\":\"task_finished\",\"status\":\"timed_out\"}".to_vec();
    let event = EventAppend {
        seq: 1,
        kind: "task_finished".into(),
        raw_len: body.len() as u64,
        body,
    };
    let settlement = TerminalAdmissionGate {
        refuse: false,
        calls: std::cell::Cell::new(0),
    };
    let publication = terminal_publication(&task, &obs, &event, &Capture, &settlement, &Projection);
    let evidence = if cancelled {
        world.store.apply_lifecycle(
            &spawned.evidence.binding,
            Some(&spawned.fence),
            spawned.evidence.revision,
            &LifecycleDelta::CancelCommitted(CancelIntent {
                sequence: 1,
                reason: "user requested cancellation".into(),
                accepted_at: "2026-01-10T10:01:00+00:00".into(),
            }),
            later(5),
        )?
    } else {
        spawned.evidence.clone()
    };
    let fence = evidence.ownership.fence().unwrap();
    world
        .store
        .publish_task_terminal(
            &evidence.binding,
            &fence,
            evidence.revision,
            &publication,
            later(5),
        )
        .map(|_| ())
}

fn status(world: &crate::fixture_support::World) -> String {
    one::<String>(
        &world.db(),
        "SELECT status FROM task_facts WHERE id=?1",
        [A],
    )
}

#[test]
fn timed_out_without_a_result_witness_is_refused() {
    let world = world();
    let spawned = spawn_task(&world, A, 101, "Time out without a result.");
    let before = world.watch();
    assert!(matches!(
        publish_timed_out(&world, &spawned, 1, None, false),
        Err(Error::InvalidOwnership)
    ));
    assert_eq!(world.watch(), before);
    assert_eq!(status(&world), "running");
}

#[test]
fn timed_out_after_a_committed_cancel_is_refused() {
    let world = world();
    let spawned = spawn_task(&world, A, 102, "Cancel then claim timeout.");
    assert!(matches!(
        publish_timed_out(&world, &spawned, 1, Some(false), true),
        Err(Error::InvalidOwnership)
    ));
    assert_eq!(status(&world), "running");
}

#[test]
fn timed_out_with_a_failed_result_is_accepted_for_nonzero_and_zero_exit() {
    for (exit, byte) in [(7, 103), (0, 104)] {
        let world = world();
        let spawned = spawn_task(&world, A, byte, "Result recorded but unsuccessful.");
        publish_timed_out(&world, &spawned, exit, Some(false), false).unwrap();
        assert_eq!(status(&world), "timed_out");
        assert_eq!(
            one::<i64>(
                &world.db(),
                "SELECT exit_code FROM task_facts WHERE id=?1",
                [A]
            ),
            i64::from(exit)
        );
        assert_eq!(
            one::<i64>(
                &world.db(),
                "SELECT eof_seq FROM event_streams WHERE task=?1",
                [A]
            ),
            1
        );
    }
}

#[test]
fn timed_out_with_a_success_result_is_refused() {
    for (exit, byte) in [(0, 105), (7, 106)] {
        let world = world();
        let spawned = spawn_task(&world, A, byte, "Successful result cannot time out.");
        let before = world.watch();
        assert!(matches!(
            publish_timed_out(&world, &spawned, exit, Some(true), false),
            Err(Error::InvalidOwnership)
        ));
        assert_eq!(world.watch(), before);
        assert_eq!(status(&world), "running");
    }
}

#[test]
fn timed_out_task_cannot_be_reowned_by_a_later_lifecycle_delta() {
    let world = world();
    let spawned = spawn_task(&world, A, 107, "Terminal task stays terminal.");
    publish_timed_out(&world, &spawned, 7, Some(false), false).unwrap();
    assert!(matches!(
        world.store.apply_lifecycle(
            &spawned.evidence.binding,
            Some(&spawned.fence),
            spawned.evidence.revision,
            &LifecycleDelta::CancelCommitted(CancelIntent {
                sequence: 1,
                reason: "late cancellation".into(),
                accepted_at: "2026-01-10T10:06:00+00:00".into(),
            }),
            later(6),
        ),
        Err(Error::OwnershipConflict)
    ));
    assert_eq!(status(&world), "timed_out");
}
