use super::support::*;
use crate::fixture_support::{A, world};
use hf_domain::task_lifecycle::CancelRequest;
use hf_storage::Error;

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
