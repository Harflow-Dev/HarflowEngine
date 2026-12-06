use super::support::*;
use crate::fixture_support::{A, world};
use hf_domain::{
    process::ProcessExit,
    task_lifecycle::{
        CancelRequest, Completeness, ExecutionObservation, ObligationItem, ObligationWitness,
        ResultWitness,
    },
};
use hf_storage::{Error, EventAppend};
use std::cell::Cell;

struct Capture;
impl hf_application::task_lifecycle::DurableCaptureAdmission for Capture {
    fn admit(
        &self,
        _: &hf_application::task_lifecycle::DurableCaptureRequest<'_>,
    ) -> Result<(), hf_application::task_lifecycle::CaptureAdmissionRefused> {
        Ok(())
    }
}

struct IncidentalAdmission;
impl hf_application::task_runtime::IncidentalStopAdmission for IncidentalAdmission {
    fn admit(
        &self,
        _: &hf_domain::task_lifecycle::LifecycleEvidence,
        _: &ExecutionObservation,
    ) -> Result<(), hf_application::task_runtime::InvalidIntent> {
        Ok(())
    }
}

struct PublicationSnapshot {
    watch: i64,
    commit: i64,
    watermark: u64,
    evidence: hf_domain::task_lifecycle::LifecycleEvidence,
    header: Vec<u8>,
}

fn snapshot(
    world: &crate::fixture_support::World,
    binding: &hf_domain::task_lifecycle::LifecycleBinding,
) -> PublicationSnapshot {
    PublicationSnapshot {
        watch: world.watch(),
        commit: commit_sequence(world),
        watermark: watermark_sequence(world),
        evidence: world
            .store
            .read_lifecycle(binding, later(5))
            .unwrap()
            .unwrap(),
        header: world
            .db()
            .query_row("SELECT header FROM task_headers WHERE id=?1", [A], |row| {
                row.get(0)
            })
            .unwrap(),
    }
}

fn assert_unpublished(
    world: &crate::fixture_support::World,
    spawned: &super::super::support::SpawnedTask,
    before: PublicationSnapshot,
    settlement: &super::super::support::TerminalAdmissionGate,
    projection: &super::super::support::TerminalProjectionGate,
) {
    assert_eq!(world.watch(), before.watch);
    assert_eq!(commit_sequence(world), before.commit);
    assert_eq!(watermark_sequence(world), before.watermark);
    assert_eq!(
        world
            .store
            .read_lifecycle(&spawned.evidence.binding, later(5))
            .unwrap()
            .unwrap(),
        before.evidence
    );
    let header: Vec<u8> = world
        .db()
        .query_row("SELECT header FROM task_headers WHERE id=?1", [A], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(header, before.header);
    assert_eq!(
        crate::fixture_support::one::<String>(
            &world.db(),
            "SELECT status FROM task_facts WHERE id=?1",
            [A]
        ),
        "running"
    );
    assert_eq!(
        crate::fixture_support::count(&world.db(), "event_streams", "task", A),
        0
    );
    assert!(
        world
            .store
            .pending_cancel_request(&spawned.evidence.binding, later(5))
            .unwrap()
    );
    assert_eq!(settlement.calls.get(), 0);
    assert_eq!(projection.calls.get(), 0);
}

fn qualified_observation(
    binding: &hf_domain::task_lifecycle::LifecycleBinding,
) -> ExecutionObservation {
    use super::super::support::{digest, id};
    let turn = binding.attempt.clone();
    ExecutionObservation {
        result: Some(ResultWitness {
            turn: turn.clone(),
            digest: digest(b"current successful result"),
            source_end: 20,
            success: true,
        }),
        exit: ProcessExit::Code(0),
        drained: true,
        input_closed: true,
        stdout_end: 20,
        obligations: Completeness::Complete,
        obligation_witness: Some(ObligationWitness {
            turn,
            record_digest: digest(b"settled obligation inventory"),
            source_start: 0,
            source_end: 20,
            observed_items: vec![
                ObligationItem {
                    id: id(97),
                    failed: true,
                },
                ObligationItem {
                    id: id(98),
                    failed: false,
                },
            ],
        }),
        ..ExecutionObservation::default()
    }
}

#[test]
fn a_mismatched_lifecycle_binding_cannot_create_a_request() {
    let world = world();
    let spawned = spawn_task(&world, A, 97, "Reject a mismatched binding.");
    let mut wrong = spawned.evidence.binding.clone();
    wrong.attempt = id(129);
    assert!(
        world
            .store
            .request_cancel(&request(wrong, REQUESTED_AT), later(5))
            .is_err()
    );
    assert_eq!(cancel_rows(&world, A), 0);
}

#[test]
fn invalid_reason_or_timestamp_is_rejected_without_writing() {
    let world = world();
    let spawned = spawn_task(&world, A, 94, "Reject malformed requests.");
    for (reason, timestamp) in [
        ("other", REQUESTED_AT),
        ("user_requested", "2026-01-10T10:01:00+00:00"),
        ("user_requested", "2026-01-10T10:01:00"),
        ("user_requested", "2026-01-10 10:01:00Z"),
        ("user_requested", "2026-01-10T10:01:00z"),
        ("user_requested", "2026-01-10T10:01:00.1234567Z"),
    ] {
        let invalid = CancelRequest {
            binding: spawned.evidence.binding.clone(),
            reason: reason.into(),
            requested_at: timestamp.into(),
        };
        assert!(matches!(
            world.store.request_cancel(&invalid, later(5)),
            Err(Error::InvalidOwnership)
        ));
        assert_eq!(cancel_rows(&world, A), 0);
    }
}

#[test]
fn cancel_request_table_enforces_its_byte_bounds() {
    let world = world();
    let spawned = spawn_task(&world, A, 99, "Keep request row bounds in SQLite.");
    let binding = &spawned.evidence.binding;
    let raw = world.raw();
    let insert = |reason: &str, requested_at: &str| {
        raw.execute(
            "INSERT INTO cancel_requests(task,operation,attempt,generation,reason,requested_at) VALUES(?1,?2,?3,?4,?5,?6)",
            rusqlite::params![binding.task.as_str(), binding.operation.as_str(), binding.attempt.as_str(), binding.generation.as_str(), reason, requested_at],
        )
    };

    assert!(insert(&"x".repeat(1025), REQUESTED_AT).is_err());
    assert!(insert("user_requested", &"x".repeat(129)).is_err());
    assert_eq!(cancel_rows(&world, A), 0);
}

#[test]
fn terminal_publication_ignores_an_unadopted_cancel_request() {
    let world = world();
    let spawned = spawn_task(&world, A, 95, "Finish before cancellation is adopted.");
    let request = request(spawned.evidence.binding.clone(), REQUESTED_AT);
    world.store.request_cancel(&request, later(5)).unwrap();

    super::super::terminal::publish(&world, &spawned, "completed", 0, false).unwrap();
    assert_eq!(
        crate::fixture_support::one::<String>(
            &world.db(),
            "SELECT status FROM task_facts WHERE id=?1",
            [A]
        ),
        "completed"
    );
    assert_eq!(cancel_rows(&world, A), 1);
    let evidence = world
        .store
        .read_lifecycle(&spawned.evidence.binding, later(5))
        .unwrap()
        .unwrap();
    assert_eq!(evidence.cancel, None);
}

#[test]
fn pending_cancel_atomically_refuses_qualified_incidental_publication() {
    use super::super::support::{TerminalAdmissionGate, TerminalProjectionGate};

    let world = world();
    let spawned = spawn_task(&world, A, 96, "Preserve a pending cancellation.");
    world
        .store
        .request_cancel(
            &request(spawned.evidence.binding.clone(), REQUESTED_AT),
            later(5),
        )
        .unwrap();
    let before = snapshot(&world, &spawned.evidence.binding);
    let observation = qualified_observation(&spawned.evidence.binding);
    let mut task = super::super::support::task_for_spawn(A, &spawned.intent, &spawned.child);
    task.facts.status = "completed".into();
    task.facts.exit_code = Some(0);
    task.facts.finished_at = Some("2026-01-10T10:05:00+00:00".into());
    task.facts.finished_at_us = Some(1_768_039_500_000_000);
    task.facts.output_drained = true;
    task.header = br#"{"status":"completed"}"#.to_vec();
    task.status = task.header.clone();
    let body = br#"{"kind":"task_finished","status":"completed"}"#.to_vec();
    let event = EventAppend {
        seq: 1,
        kind: "task_finished".into(),
        raw_len: body.len() as u64,
        body,
    };
    let capture = Capture;
    let settlement = TerminalAdmissionGate {
        refuse: false,
        calls: Cell::new(0),
    };
    let projection = TerminalProjectionGate {
        refuse: false,
        calls: Cell::new(0),
    };
    let publication = super::super::support::terminal_publication(
        &task,
        &observation,
        &event,
        &capture,
        &settlement,
        &projection,
    );

    assert!(matches!(
        world.store.publish_task_terminal_incidental(
            &spawned.evidence.binding,
            &spawned.fence,
            spawned.evidence.revision,
            &publication,
            &IncidentalAdmission,
            later(5)
        ),
        Ok(None)
    ));
    assert_unpublished(&world, &spawned, before, &settlement, &projection);
}
