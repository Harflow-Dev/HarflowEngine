use super::support::*;
use crate::fixture_support::{self, A, B, world};
use hf_domain::task_lifecycle::CancelRequestOutcome;
use std::{
    fs::File,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Debug, Default)]
struct FailFlush {
    calls: AtomicUsize,
    fail_at: AtomicUsize,
}
impl hf_application::durability::FlushPort for FailFlush {
    fn flush(&self, _: &File) -> std::io::Result<()> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.fail_at.load(Ordering::SeqCst) {
            Err(std::io::Error::other(
                "injected postcommit watermark flush failure",
            ))
        } else {
            Ok(())
        }
    }
}

#[test]
fn request_is_durable_idempotent_and_does_not_advance_fenced_or_watch_revisions() {
    let world = world();
    let spawned = spawn_task(&world, A, 91, "Cancel this task.");
    let before = spawned.evidence.clone();
    let watch = world.watch();
    let sequence = commit_sequence(&world);
    let watermark = watermark_sequence(&world);
    let first = request(spawned.evidence.binding.clone(), REQUESTED_AT);

    assert_eq!(
        world.store.request_cancel(&first, later(5)).unwrap(),
        CancelRequestOutcome::Requested(first.clone())
    );
    assert_eq!(cancel_rows(&world, A), 1);
    assert_eq!(world.watch(), watch);
    assert_eq!(commit_sequence(&world), sequence + 1);
    assert_eq!(watermark_sequence(&world), watermark + 1);
    let after = world
        .store
        .read_lifecycle(&before.binding, later(5))
        .unwrap()
        .unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.ownership.revision, before.ownership.revision);
    assert_eq!(after.cancel, None);
    assert!(
        world
            .store
            .pending_cancel_request(&before.binding, later(5))
            .unwrap()
    );

    let mut replay = request(before.binding.clone(), "2026-01-10T10:02:00Z");
    replay.reason = "different_valid_reason".into();
    assert_eq!(
        world.store.request_cancel(&replay, later(5)).unwrap(),
        CancelRequestOutcome::AlreadyRequested(first)
    );
    assert_eq!(cancel_rows(&world, A), 1);
    assert_eq!(world.watch(), watch);
    assert_eq!(commit_sequence(&world), sequence + 1);
    assert_eq!(watermark_sequence(&world), watermark + 1);
}

#[test]
fn concurrent_retries_commit_one_request_and_publish_no_watch_revision() {
    use std::sync::{Arc, Barrier};

    let world = world();
    let spawned = spawn_task(&world, A, 95, "Race cancellation retries.");
    let request = request(spawned.evidence.binding.clone(), REQUESTED_AT);
    let barrier = Arc::new(Barrier::new(3));
    let before_sequence = commit_sequence(&world);
    let before_mark = watermark_sequence(&world);
    let before_watch = world.watch();
    let store = &world.store;
    let outcomes = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let barrier = barrier.clone();
                let request = &request;
                scope.spawn(move || {
                    barrier.wait();
                    store.request_cancel(request, later(5))
                })
            })
            .collect();
        barrier.wait();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });

    assert_eq!(outcomes.len(), 2, "both concurrent calls completed");
    let winners: Vec<_> = outcomes
        .iter()
        .filter_map(|outcome| match outcome {
            Ok(CancelRequestOutcome::Requested(first)) => Some(first),
            _ => None,
        })
        .collect();
    assert_eq!(
        winners,
        [&request],
        "exactly one call committed the request"
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| {
                matches!(
                    outcome,
                    Ok(CancelRequestOutcome::AlreadyRequested(_)) | Err(hf_storage::Error::Busy)
                )
            })
            .count(),
        1,
        "the other simultaneous call either observed the request or the same-Store try-lock"
    );
    assert_eq!(cancel_rows(&world, A), 1);
    assert_eq!(world.watch(), before_watch);
    assert_eq!(commit_sequence(&world), before_sequence + 1);
    assert_eq!(watermark_sequence(&world), before_mark + 1);

    let replay_sequence = commit_sequence(&world);
    let replay_mark = watermark_sequence(&world);
    let replay_watch = world.watch();
    let replay_rows = cancel_rows(&world, A);
    assert_eq!(
        world.store.request_cancel(&request, later(5)).unwrap(),
        CancelRequestOutcome::AlreadyRequested(request)
    );
    assert_eq!(cancel_rows(&world, A), replay_rows);
    assert_eq!(commit_sequence(&world), replay_sequence);
    assert_eq!(watermark_sequence(&world), replay_mark);
    assert_eq!(world.watch(), replay_watch);
}

#[test]
fn postcommit_watermark_failure_is_unknown_and_poisoned_retry_cannot_duplicate() {
    let flush = Arc::new(FailFlush::default());
    let world = fixture_support::world_with_options(
        hf_storage::WriterOptions::suppressed().with_flush(flush.clone()),
    );
    let spawned = spawn_task(&world, A, 97, "Observe postcommit request uncertainty.");
    let request = request(spawned.evidence.binding.clone(), REQUESTED_AT);
    let before_sequence = commit_sequence(&world);
    let before_mark = watermark_sequence(&world);
    let before_watch = world.watch();
    // One preflush succeeds; the postcommit watermark flush fails after SQLite commits.
    flush
        .fail_at
        .store(flush.calls.load(Ordering::SeqCst) + 2, Ordering::SeqCst);

    assert!(matches!(
        world.store.request_cancel(&request, later(5)),
        Err(hf_storage::Error::CommitOutcomeUnknown)
    ));
    assert_eq!(cancel_rows(&world, A), 1);
    assert_eq!(commit_sequence(&world), before_sequence + 1);
    assert_eq!(world.watch(), before_watch);
    let post_failure_sequence = commit_sequence(&world);
    let post_failure_mark = watermark_sequence(&world);
    let post_failure_watermark =
        std::fs::read(world.root.join(hf_application::watermark::NAME)).unwrap();
    let post_failure_rows = cancel_rows(&world, A);
    assert_eq!(post_failure_sequence, before_sequence + 1);
    assert_eq!(post_failure_rows, 1);
    assert!(post_failure_mark >= before_mark);

    assert!(matches!(
        world.store.request_cancel(&request, later(5)),
        Err(hf_storage::Error::WatermarkUnrecorded)
    ));
    assert_eq!(cancel_rows(&world, A), post_failure_rows);
    assert_eq!(commit_sequence(&world), post_failure_sequence);
    assert_eq!(watermark_sequence(&world), post_failure_mark);
    assert_eq!(
        std::fs::read(world.root.join(hf_application::watermark::NAME)).unwrap(),
        post_failure_watermark
    );
    assert_eq!(world.watch(), before_watch);
}

#[test]
fn rowless_terminal_and_timed_out_rows_are_terminal_but_live_rowless_rows_are_unknown() {
    let world = world();
    world.add(&fixture_support::done(A));
    assert_eq!(
        world
            .store
            .request_cancel(&request(legacy_binding(&world, A), REQUESTED_AT), later(5))
            .unwrap(),
        CancelRequestOutcome::AlreadyTerminal {
            status: "completed".into()
        }
    );
    assert_eq!(cancel_rows(&world, A), 0);

    world.add(&fixture_support::task(B, "running", None, false));
    assert_eq!(
        world
            .store
            .request_cancel(&request(legacy_binding(&world, B), REQUESTED_AT), later(5))
            .unwrap(),
        CancelRequestOutcome::UnknownTask
    );
    assert_eq!(cancel_rows(&world, B), 0);

    const TIMED_OUT: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    world.add(&fixture_support::task(
        TIMED_OUT,
        "timed_out",
        Some(124),
        true,
    ));
    assert_eq!(
        world
            .store
            .request_cancel(
                &request(legacy_binding(&world, TIMED_OUT), REQUESTED_AT),
                later(5)
            )
            .unwrap(),
        CancelRequestOutcome::AlreadyTerminal {
            status: "timed_out".into()
        }
    );
    assert_eq!(cancel_rows(&world, TIMED_OUT), 0);
}

#[test]
fn terminal_status_takes_precedence_over_an_unadopted_request_and_blocks_adoption() {
    let world = world();
    let spawned = spawn_task(&world, A, 96, "Finish before adoption.");
    let first = request(spawned.evidence.binding.clone(), REQUESTED_AT);
    world.store.request_cancel(&first, later(5)).unwrap();
    world
        .raw()
        .execute(
            "UPDATE task_facts SET status='timed_out', exit_code=124, finished_at='2026-01-10T10:05:00+00:00', finished_at_us=1768039500000000, output_drained=1 WHERE id=?1",
            [A],
        )
        .unwrap();

    assert_eq!(
        world.store.request_cancel(&first, later(5)).unwrap(),
        CancelRequestOutcome::AlreadyTerminal {
            status: "timed_out".into()
        }
    );
    assert_eq!(cancel_rows(&world, A), 1);
    assert!(matches!(
        world.store.adopt_cancel_request(
            &spawned.evidence.binding,
            &spawned.fence,
            spawned.evidence.revision,
            later(5),
        ),
        Err(hf_storage::Error::OwnershipConflict)
    ));
}

#[test]
fn claimed_phase_is_not_requestable_even_if_a_task_row_exists() {
    let world = world();
    let launch_request = super::super::support::request(&world.store, 98);
    let prepared = world
        .store
        .prepare_launch_intent(
            &launch_request,
            &create(A, "Request must wait for spawn observation."),
            &super::super::support::IntentGate {
                refuse: false,
                calls: std::cell::Cell::new(0),
            },
            later(5),
        )
        .unwrap();
    super::super::support::claim(&world.store, &prepared.binding);
    world.add(&fixture_support::task(A, "running", None, false));

    assert_eq!(
        world
            .store
            .request_cancel(&request(prepared.binding, REQUESTED_AT), later(5))
            .unwrap(),
        CancelRequestOutcome::UnknownTask
    );
    assert_eq!(cancel_rows(&world, A), 0);
}

#[test]
fn released_ownership_does_not_adopt_a_pending_cancel_request() {
    use hf_domain::{
        ownership::{CaptureAudit, ReleaseProof},
        process::ProcessExit,
    };

    let world = world();
    let spawned = spawn_task(&world, A, 99, "Release with a pending cancel request.");
    let pending = request(spawned.evidence.binding.clone(), REQUESTED_AT);
    world.store.request_cancel(&pending, later(5)).unwrap();
    let child = spawned.evidence.ownership.child.clone().unwrap();
    let released = world
        .store
        .ownership_release(
            &spawned.evidence.binding.operation,
            &spawned.evidence.binding.generation,
            spawned.evidence.ownership.revision,
            Some(&spawned.evidence.ownership.fence().unwrap()),
            &ReleaseProof::Terminal {
                evidence: id(100),
                owner_dead: true,
                child,
                exit: ProcessExit::Code(0),
                drain_complete: true,
                containment_complete: true,
                capture: CaptureAudit::Lossless,
            },
            later(5),
        )
        .unwrap();
    assert_eq!(released.phase, hf_domain::ownership::Phase::Released);
    world
        .raw()
        .execute(
            "UPDATE lifecycle_records SET revision=?2 WHERE task=?1",
            rusqlite::params![A, released.revision as i64],
        )
        .unwrap();
    let current = world
        .store
        .read_lifecycle(&spawned.evidence.binding, later(5))
        .unwrap()
        .unwrap();

    assert!(matches!(
        world.store.adopt_cancel_request(
            &spawned.evidence.binding,
            &released.fence().unwrap(),
            current.revision,
            later(5),
        ),
        Err(hf_storage::Error::OwnershipConflict)
    ));
    assert!(matches!(
        world.store.request_cancel(&pending, later(5)).unwrap(),
        hf_domain::task_lifecycle::CancelRequestOutcome::AlreadyRequested(_)
    ));
    assert!(
        world
            .store
            .pending_cancel_request(&spawned.evidence.binding, later(5))
            .unwrap()
    );
}
