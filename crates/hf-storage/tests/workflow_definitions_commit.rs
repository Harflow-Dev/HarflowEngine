#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The commit path of definition writes: a failure before the commit rolls back, a failure
//! after it is `CommitOutcomeUnknown` without a retry, and a fenced or replaced root takes
//! no write. The in-crate stage hooks need the crate's own test harness, so the post-commit
//! failure is injected through the watermark flush seam.
mod common;
mod fixture_support;
mod watermark_support;
mod workflow_definitions_support;
use common::deadline;
use fixture_support::{later, world};
use hf_storage::{Change, Error, Put};
use std::{
    cell::Cell,
    fs,
    sync::Arc,
    time::{Duration, Instant},
};
use watermark_support::{
    Recorder, database_seq, file_of, generation, initialized, reopen, session, write_file,
};
use workflow_definitions_support::{document, names, put_one, seed};

#[test]
fn a_failure_after_the_commit_is_unknown_runs_the_closure_once_and_keeps_the_row() {
    let port = Arc::new(Recorder::default());
    let (state, store) = initialized(port.clone());
    let root = &state.root;
    seed(&store, "before", b"1");
    assert_eq!(database_seq(root), 1);
    // The pre-flush succeeds and the post-commit flush of the watermark fails.
    port.fail_after(1);
    let runs = Cell::new(0);
    let result = store.workflow_definitions_write(deadline(), |rows| {
        runs.set(runs.get() + 1);
        assert_eq!(rows.put("after", b"2").unwrap(), Put::Inserted);
        Ok::<_, ()>(Change::Changed(()))
    });
    assert!(
        matches!(result, Err(Error::CommitOutcomeUnknown)),
        "{result:?}"
    );
    assert_eq!(runs.get(), 1, "the closure is never retried");
    // The commit is durable in the database even though it was not acknowledged.
    assert_eq!(database_seq(root), 2);
    port.heal();
    let reader = session(root).unwrap();
    assert_eq!(names(&reader), ["after", "before"]);
    assert_eq!(document(&reader, "after").as_deref(), Some(&b"2"[..]));
    // The handle is poisoned: the next write is refused without running the closure.
    let refused_runs = Cell::new(0);
    let refused = store.workflow_definitions_write(deadline(), |_| {
        refused_runs.set(1);
        Ok::<_, ()>(Change::Changed(()))
    });
    assert!(
        matches!(refused, Err(Error::WatermarkUnrecorded)),
        "{refused:?}"
    );
    assert_eq!(refused_runs.get(), 0);
    // A fresh handle on the same root writes normally and sees the unacknowledged row.
    let other = reopen(root, Arc::new(Recorder::default())).unwrap();
    assert_eq!(put_one(&other, "after", b"3"), Put::Replaced);
    assert_eq!(database_seq(root), 3);
}

#[test]
fn a_failed_pre_commit_flush_runs_no_closure_and_commits_nothing() {
    let port = Arc::new(Recorder::default());
    let (state, store) = initialized(port.clone());
    let root = &state.root;
    port.fail_after(0);
    let runs = Cell::new(0);
    let result = store.workflow_definitions_write(deadline(), |rows| {
        runs.set(runs.get() + 1);
        let _ = rows.put("never", b"1").unwrap();
        Ok::<_, ()>(Change::Changed(()))
    });
    assert!(
        matches!(result, Err(Error::WatermarkUnrecorded)),
        "{result:?}"
    );
    assert_eq!(runs.get(), 0);
    assert_eq!(database_seq(root), 0);
    port.heal();
    assert!(names(&session(root).unwrap()).is_empty());
}

#[test]
fn a_deadline_that_passes_before_the_commit_rolls_the_write_back() {
    let w = world();
    let limit = Instant::now() + Duration::from_millis(400);
    let runs = Cell::new(0);
    let result = w.store.workflow_definitions_write(limit, |rows| {
        runs.set(runs.get() + 1);
        assert_eq!(rows.put("late", b"1").unwrap(), Put::Inserted);
        std::thread::sleep(Duration::from_millis(600));
        Ok::<_, ()>(Change::Changed(()))
    });
    assert!(matches!(result, Err(Error::DeadlineExceeded)), "{result:?}");
    assert_eq!(runs.get(), 1);
    assert!(names(&w.session()).is_empty());
    // The store takes the next write normally.
    seed(&w.store, "next", b"1");
    assert_eq!(names(&w.session()), ["next"]);
}

#[test]
fn a_store_below_its_watermark_is_commit_lost_and_takes_no_definition_write() {
    let port = Arc::new(Recorder::default());
    let (state, store) = initialized(port);
    let root = &state.root;
    seed(&store, "one", b"1");
    let generation = generation(root);
    write_file(root, &file_of(&generation, Some(5), Some(1)));
    let runs = Cell::new(0);
    let result = store.workflow_definitions_write(deadline(), |rows| {
        runs.set(runs.get() + 1);
        let _ = rows.put("two", b"2").unwrap();
        Ok::<_, ()>(Change::Changed(()))
    });
    assert!(matches!(result, Err(Error::CommitLost)), "{result:?}");
    assert_eq!(runs.get(), 0);
    assert_eq!(database_seq(root), 1, "nothing committed");
}

#[test]
fn a_replaced_root_refuses_writes_and_reads() {
    let w = world();
    seed(&w.store, "one", b"1");
    let session = w.session();
    let moved = w.scratch.path().join("moved");
    fs::rename(&w.root, &moved).unwrap();
    fs::create_dir(&w.root).unwrap();
    let runs = Cell::new(0);
    let written = w.store.workflow_definitions_write(later(5), |rows| {
        runs.set(runs.get() + 1);
        let _ = rows.put("two", b"2").unwrap();
        Ok::<_, ()>(Change::Changed(()))
    });
    assert!(written.is_err(), "{written:?}");
    let read = session.workflow_definitions(later(5), |rows| rows.list());
    assert!(matches!(read, Err(Error::Replaced)), "{read:?}");
    // Nothing reached the original files.
    let original = rusqlite::Connection::open_with_flags(
        moved.join("store.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let count: i64 = original
        .query_row("SELECT count(*) FROM workflow_definitions", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 1);
}
