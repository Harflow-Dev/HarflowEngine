#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Writer inventory, lifecycle writers: each production entry is driven and the watch
//! revision (and the served projection) is compared before and after. See the writer table
//! in docs/task-list-watch.md. "Allowed false positive": a publish for a change no header
//! read serves; the contract permits it.
use super::{support::Fixture, writers_support::*};
use crate::Store;
use hf_domain::{
    capture::{CaptureBinding, CaptureProgress, FileIdentity},
    process::ProcessExit,
    task_lifecycle::{
        CancelRequest, CancelRequestOutcome, ExecutionObservation, LifecycleDelta,
        LifecycleEvidence,
    },
};

fn spawned(fixture: &Fixture, op: u8) -> (Store, Launch, LifecycleEvidence) {
    let store = init(fixture);
    let launch = claimed(&store, op);
    let evidence = spawn(&store, &launch);
    (store, launch, evidence)
}

#[test]
fn launch_writers_before_the_task_record_publish_nothing() {
    let fixture = Fixture::new("writers-pre-task");
    let store = init(&fixture);
    let start = revision(&fixture);
    // prepare_launch_intent: reservation and launch row only.
    let (_, prepared) = prepare(&store, 10, TASK);
    // apply_lifecycle(OwnerClaimed) with no task record: persist() does not publish.
    claim(&store, &prepared.binding);
    // record_launch_not_started: refused before any task record exists.
    let (_, second) = prepare(&store, 20, "task-aaaa0002");
    store
        .record_launch_not_started(
            &second.binding,
            None,
            0,
            "unsupported_version",
            &Open,
            later(),
        )
        .unwrap();
    assert_eq!(revision(&fixture), start);
}

#[test]
fn spawn_publishes_and_acceptance_and_capture_do_not() {
    let fixture = Fixture::new("writers-accept");
    let store = init(&fixture);
    let launch = claimed(&store, 10);
    let before_spawn = snapshot(&fixture, TASK);
    let spawned = spawn(&store, &launch);
    let after_spawn = snapshot(&fixture, TASK);
    assert!(
        after_spawn.0 > before_spawn.0,
        "publish_launch_spawn publishes"
    );
    assert_ne!(
        after_spawn.1, before_spawn.1,
        "the spawn serves a new record"
    );
    let accepted = store
        .record_launch_acceptance(
            &spawned.binding,
            &spawned.ownership.fence().unwrap(),
            spawned.revision,
            &readiness(&launch.child),
            &Open,
            later(),
        )
        .unwrap();
    // The acceptance raises the ownership revision and the lifecycle revision together, so
    // the join predicate still holds and the served owner is the same value.
    assert_quiet(&fixture, TASK, &after_spawn, "record_launch_acceptance");
    let binding = CaptureBinding {
        fence: accepted.ownership.fence().unwrap(),
        child: launch.child.clone(),
        stdout: FileIdentity {
            device: 1,
            inode: 10,
        },
        stderr: FileIdentity {
            device: 1,
            inode: 20,
        },
    };
    store.capture_begin(&binding, later()).unwrap();
    assert_quiet(&fixture, TASK, &after_spawn, "capture_begin");
    let progress = CaptureProgress {
        revision: 1,
        stdout: 5,
        stderr: 4,
        stdout_eof: true,
        stderr_eof: true,
        loss: false,
    };
    store
        .capture_publish(&binding, 0, &progress, later())
        .unwrap();
    assert_quiet(&fixture, TASK, &after_spawn, "capture_publish");
    store
        .capture_finish(&binding, 1, ProcessExit::Code(0), later())
        .unwrap();
    assert_quiet(&fixture, TASK, &after_spawn, "capture_finish");
    terminal(&store, &launch, &accepted, "completed", 1).unwrap();
    assert!(
        revision(&fixture) > after_spawn.0,
        "publish_task_terminal rewrites the header"
    );
}

#[test]
fn lifecycle_writers_are_allowed_false_positives_once_the_task_exists() {
    let fixture = Fixture::new("writers-lifecycle");
    let (store, _, spawned) = spawned(&fixture, 10);
    let fence = spawned.ownership.fence().unwrap();
    // apply_lifecycle: evidence is not a served field, but persist publishes whenever a
    // task record exists (allowed false positive).
    let before = revision(&fixture);
    let observed = ExecutionObservation {
        input_closed: true,
        ..ExecutionObservation::default()
    };
    let evidence = store
        .apply_lifecycle(
            &spawned.binding,
            Some(&fence),
            spawned.revision,
            &LifecycleDelta::ObservationCommitted(observed.clone()),
            later(),
        )
        .unwrap();
    let after_apply = revision(&fixture);
    assert!(
        after_apply > before,
        "apply_lifecycle publishes with a task record"
    );
    // apply_lifecycle_events: same persist path, with an event batch.
    let body = br#"{"kind":"assistant"}"#.to_vec();
    let event = crate::EventAppend {
        seq: 1,
        kind: "assistant".into(),
        raw_len: body.len() as u64,
        body,
    };
    let progressed = ExecutionObservation {
        stdout_end: 8,
        ..observed
    };
    store
        .apply_lifecycle_events(
            &evidence.binding,
            Some(&fence),
            evidence.revision,
            &LifecycleDelta::ObservationCommitted(progressed),
            &crate::LifecycleEventPublication {
                session: None,
                quota: None,
                events: std::slice::from_ref(&event),
                capture: &Open,
            },
            later(),
        )
        .unwrap();
    assert!(
        revision(&fixture) > after_apply,
        "apply_lifecycle_events publishes"
    );
}

#[test]
fn cancel_request_and_event_writers_are_quiet_and_adoption_publishes() {
    let fixture = Fixture::new("writers-cancel");
    let (store, launch, spawned) = spawned(&fixture, 10);
    let fence = spawned.ownership.fence().unwrap();
    let before = snapshot(&fixture, TASK);
    // Each entry point on its own fresh request: only the request row is written.
    let request = CancelRequest {
        binding: spawned.binding.clone(),
        reason: "user_requested".into(),
        requested_at: "2026-01-10T10:01:00Z".into(),
    };
    let outcome = store.request_cancel(&request, later()).unwrap();
    assert!(matches!(outcome, CancelRequestOutcome::Requested(_)));
    assert_quiet(&fixture, TASK, &before, "request_cancel");
    let replay = store.request_cancel(&request, later()).unwrap();
    assert!(matches!(replay, CancelRequestOutcome::AlreadyRequested(_)));
    assert_quiet(&fixture, TASK, &before, "request_cancel replay");
    // append_event: the event log is a separate namespace.
    let body = br#"{"kind":"assistant"}"#.to_vec();
    let event = crate::EventAppend {
        seq: 1,
        kind: "assistant".into(),
        raw_len: body.len() as u64,
        body,
    };
    let facts = hf_domain::event_read::LogFacts {
        task_status: Some("running".into()),
        available: true,
        capture: hf_domain::event_read::CaptureState::Live,
        output_drained: None,
        eof_finished_seq: None,
        within_grace: false,
    };
    store
        .append_event(&tid(TASK), &event, &facts, later())
        .unwrap();
    assert_quiet(&fixture, TASK, &before, "append_event");
    // adopt_cancel_request commits the intent through lifecycle_write::persist.
    store
        .adopt_cancel_request(&spawned.binding, &fence, spawned.revision, later())
        .unwrap();
    assert!(
        revision(&fixture) > before.0,
        "adopt_cancel_request publishes"
    );
    let adopted = store
        .read_lifecycle(&spawned.binding, later())
        .unwrap()
        .unwrap();
    let after_adopt = revision(&fixture);
    terminal(&store, &launch, &adopted, "cancelled", 2).unwrap();
    assert!(
        revision(&fixture) > after_adopt,
        "the cancelled terminal rewrites the header"
    );
}

#[test]
fn request_task_cancel_records_a_fresh_request_quietly() {
    let fixture = Fixture::new("writers-task-cancel");
    let (store, _, _) = spawned(&fixture, 10);
    let before = snapshot(&fixture, TASK);
    let outcome = store
        .request_task_cancel(&tid(TASK), "2026-01-10T10:01:00Z", later())
        .unwrap();
    assert!(matches!(outcome, CancelRequestOutcome::Requested(_)));
    assert_quiet(&fixture, TASK, &before, "request_task_cancel");
    let replay = store
        .request_task_cancel(&tid(TASK), "2026-01-10T10:01:00Z", later())
        .unwrap();
    assert!(matches!(replay, CancelRequestOutcome::AlreadyRequested(_)));
    assert_quiet(&fixture, TASK, &before, "request_task_cancel replay");
}
