#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::support::*;
use crate::watch_errors::{PollFailure, poll_failure};
use crate::{Error, Limits, Store, WriterOptions};
use hf_application::task_watch::TaskWatchPort;
use hf_domain::task_watch::WatchState;
use rusqlite::ffi;
use std::{
    fs,
    sync::{Arc, Mutex},
};

fn sqlite(code: i32) -> Error {
    Error::Sqlite(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None))
}

#[test]
fn baseline_succeeds_while_io_lock_is_held_externally() {
    let fixture = Fixture::new("io-lock-held");
    drop(fixture.initialize());
    let io = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fixture.root().join("io.lock"))
        .unwrap();
    io.try_lock().unwrap();
    let result = watch(&fixture.root(), Clock::default())
        .execute(&request(None, 0), deadline())
        .unwrap();
    assert_eq!(result.state, WatchState::Baseline);
    assert!(result.cursor.is_some());
    io.unlock().unwrap();
}

#[test]
fn immediate_io_wait_writer_commits_while_a_watch_waits() {
    let fixture = Fixture::new("immediate-writer");
    drop(fixture.initialize());
    let writer = Arc::new(Mutex::new(
        Store::open_with(
            fixture.root(),
            Limits::default(),
            deadline(),
            crate::tests::lease::lease_port(),
            WriterOptions::suppressed(),
        )
        .unwrap(),
    ));
    let baseline = watch(&fixture.root(), Clock::default())
        .execute(&request(None, 0), deadline())
        .unwrap()
        .cursor
        .unwrap();
    let clock = Clock::default();
    let actor = writer.clone();
    clock.on_wait(move || {
        // Documents the `IoWait::Immediate` commit path during a wait; the regression guards for
        // a watcher taking `io.lock` are the io.lock-held baseline test and the atomicity test.
        let store = actor.lock().unwrap();
        publish(&store, &[("during-wait", b"committed")]);
    });
    let result = watch(&fixture.root(), clock)
        .execute(&request(Some(baseline), 2), deadline())
        .unwrap();
    assert_eq!(result.state, WatchState::Changed);
    assert_eq!(read_revision(&fixture.raw()), 1);
}

#[test]
fn raw_sqlite_busy_and_locked_are_retried_not_unavailable() {
    for code in [ffi::SQLITE_BUSY, ffi::SQLITE_LOCKED] {
        assert_eq!(poll_failure(&sqlite(code)), PollFailure::Retry);
    }
    assert_eq!(poll_failure(&Error::Busy), PollFailure::Retry);
    assert_eq!(poll_failure(&Error::DeadlineExceeded), PollFailure::Retry);
}

#[test]
fn poll_failures_outside_contention_follow_the_documented_arms() {
    assert_eq!(
        poll_failure(&sqlite(ffi::SQLITE_CORRUPT)),
        PollFailure::Unavailable
    );
    assert_eq!(
        poll_failure(&sqlite(ffi::SQLITE_CANTOPEN)),
        PollFailure::Unavailable
    );
    for error in [
        Error::Replaced,
        Error::TaskWatchUnavailable,
        Error::ReadUnavailable("store.sqlite3"),
        Error::Io(std::io::Error::from_raw_os_error(5)),
    ] {
        assert_eq!(poll_failure(&error), PollFailure::Unavailable, "{error:?}");
    }
    for error in [
        Error::WalMissing,
        Error::RecoveryInterrupted,
        Error::FutureSchema,
        Error::Fenced,
        Error::CommitLost,
    ] {
        assert_eq!(poll_failure(&error), PollFailure::Incompatible, "{error:?}");
    }
}
