#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::duplicate_mod
)]
//! Writer inventory, remaining entries: ownership, conversation, capture, events, generic
//! batches and the test-only writers. See the writer table in docs/task-list-watch.md.
#[path = "../conversation_tests/fixture.rs"]
mod conv;

use super::{support::Fixture, writers_support::*};
use crate::{EventAppend, LaunchRow, Mutation};
use hf_application::conversation::Command;
use hf_domain::{
    capture::{CaptureBinding, CaptureProgress, FileIdentity},
    event_read::{CaptureState, LogFacts},
    process::ProcessExit,
    task_read::StoredObservation,
};

#[test]
fn ownership_conversation_and_capture_writers_publish_nothing() {
    let fixture = Fixture::new("writers-private");
    let store = seed_dataset(
        crate::Store::initialize_fixture(
            fixture.root(),
            conv::limits(),
            later(),
            crate::tests::lease::lease_port(),
        )
        .unwrap(),
    );
    let start = revision(&fixture);
    // ownership_prepare, claim, record_spawn, record_acceptance.
    let enrollment = conv::seed(&store);
    // conversation_enroll and conversation_apply.
    let ledger = store.conversation_enroll(&enrollment, later()).unwrap();
    conv::apply(
        &store,
        &enrollment,
        Command::Send(conv::send_intent(&ledger, 10, "hello")),
    );
    // capture_begin, capture_publish, capture_finish.
    let binding = CaptureBinding {
        fence: enrollment.fence.clone(),
        child: enrollment.child.clone(),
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
    store
        .capture_finish(&binding, 1, ProcessExit::Code(0), later())
        .unwrap();
    // ownership_release with terminal proof.
    conv::release_source(&store, &enrollment);
    assert_eq!(revision(&fixture), start);
}

#[test]
fn batches_launch_rows_and_dataset_ensure_publish_nothing() {
    let fixture = Fixture::new("writers-generic");
    let store = init(&fixture);
    let start = revision(&fixture);
    // operations: the generic key/value batch.
    let batch = [Mutation::Insert {
        key: "k".into(),
        value: b"v".to_vec(),
    }];
    store.apply_batch(&batch, later()).unwrap();
    // runtime_init: ensure_task_dataset on an existing dataset is a no-op.
    store.ensure_task_dataset(later()).unwrap();
    // launch_attempts: pending launch rows are outside the task-header watch scope.
    store
        .put_launch_attempt(&LaunchRow::waiting_for_resources(tid(TASK)), later())
        .unwrap();
    assert_eq!(revision(&fixture), start);
}

fn task_event() -> EventAppend {
    let body = br#"{"kind":"assistant"}"#.to_vec();
    EventAppend {
        seq: 1,
        kind: "assistant".into(),
        raw_len: body.len() as u64,
        body,
    }
}

#[test]
fn test_only_writers_follow_the_same_rule() {
    let fixture = Fixture::new("writers-test-only");
    let store = init(&fixture);
    let child = process(5100);
    // create_task (test-only): a new header is served.
    let start = revision(&fixture);
    store
        .create_task(&task(TASK, "running", "Run.", &child), later())
        .unwrap();
    let created = revision(&fixture);
    assert!(created > start, "create_task publishes");
    // event_writer: the event log is a separate namespace.
    let facts = LogFacts {
        task_status: Some("running".into()),
        available: true,
        capture: CaptureState::Live,
        output_drained: None,
        eof_finished_seq: None,
        within_grace: false,
    };
    store
        .append_event(&tid(TASK), &task_event(), &facts, later())
        .unwrap();
    assert_eq!(
        revision(&fixture),
        created,
        "event appends are not header-visible"
    );
    // republish_header (test-only): replaces served header bytes.
    let observation = StoredObservation {
        recorded_status: Some("running".into()),
        active: Some(true),
        exited: None,
        drained: None,
        owned: None,
    };
    store
        .republish_header(&tid(TASK), b"h2", b"s2", &observation, later())
        .unwrap();
    assert!(revision(&fixture) > created, "republish_header publishes");
}

#[test]
fn ensure_task_dataset_inserts_the_row_without_publishing() {
    let fixture = Fixture::new("writers-dataset");
    let store = fixture.initialize();
    let rows = |f: &Fixture| -> i64 {
        f.raw()
            .query_row("SELECT count(*) FROM task_dataset", [], |r| r.get(0))
            .unwrap()
    };
    let start = revision(&fixture);
    assert_eq!(
        rows(&fixture),
        0,
        "a fixture root starts without a dataset row"
    );
    store.ensure_task_dataset(later()).unwrap();
    assert_eq!(rows(&fixture), 1, "the INSERT branch ran");
    assert_eq!(revision(&fixture), start);
}
