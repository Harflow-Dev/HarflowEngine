#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Setup-time classification: contention retries to the setup deadline, a store replaced while
//! opening is busy, anything else carries the read path's failure.
use super::support::*;
use crate::{Error, watch_errors::probe_error};
use hf_application::task_watch::{WatchControl, WatchError};
use rusqlite::ffi;
use std::time::Duration;

fn sqlite(code: i32) -> Error {
    Error::Sqlite(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None))
}

#[test]
fn raw_sqlite_busy_and_locked_out_of_open_retry_to_the_setup_deadline_then_state_busy() {
    for code in [ffi::SQLITE_BUSY, ffi::SQLITE_LOCKED] {
        let fixture = Fixture::new("qualify-busy");
        let clock = Clock::default();
        let session = watch(&fixture.root(), clock.clone());
        let deadline = clock.now() + Duration::from_millis(500);
        let mut attempts = 0;
        let outcome = session.retry_open(deadline, || {
            attempts += 1;
            Err(sqlite(code))
        });
        assert!(matches!(outcome, Err(WatchError::StateBusy)), "{code}");
        assert!(attempts > 1, "it retried before giving up");
        assert!(
            clock.now() >= deadline,
            "it ended only at the setup deadline"
        );
    }
}

#[test]
fn a_store_replaced_while_opening_is_state_busy_at_once() {
    let fixture = Fixture::new("qualify-replaced");
    let clock = Clock::default();
    let session = watch(&fixture.root(), clock.clone());
    let outcome = session.retry_open(clock.now() + Duration::from_secs(2), || {
        Err(Error::Replaced)
    });
    assert!(matches!(outcome, Err(WatchError::StateBusy)));
    assert_eq!(clock.waits(), 0);
}

#[test]
fn other_open_refusals_are_never_retried_and_are_not_busy() {
    let fixture = Fixture::new("qualify-other");
    let clock = Clock::default();
    let session = watch(&fixture.root(), clock.clone());
    let outcome = session.retry_open(clock.now() + Duration::from_secs(2), || {
        Err(Error::WalMissing)
    });
    assert!(matches!(outcome, Err(WatchError::StateIncompatible(_))));
    assert_eq!(clock.waits(), 0);
}

#[test]
fn a_probe_failure_checks_contention_before_infrastructure() {
    for code in [ffi::SQLITE_BUSY, ffi::SQLITE_LOCKED] {
        assert_eq!(probe_error(sqlite(code)), WatchError::StateBusy);
    }
    assert_eq!(
        probe_error(sqlite(ffi::SQLITE_CORRUPT)),
        WatchError::ControlUnavailable
    );
}
