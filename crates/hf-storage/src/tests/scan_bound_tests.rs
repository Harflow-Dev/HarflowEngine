#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The deadline bound on a runaway scan statement.
use crate::{Error, scan};
use rusqlite::Connection;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

#[test]
fn bounded_scan_interrupts_a_runaway_statement_at_the_deadline() {
    let (sender, receiver) = mpsc::channel();
    // Without the watchdog the statement never ends: wait on a helper thread instead.
    std::thread::spawn(move || {
        let connection = Connection::open_in_memory().unwrap();
        let started = Instant::now();
        let mut ran = false;
        let mut sqlite_error = None;
        let outcome = scan::bounded(&connection, started + Duration::from_millis(50), |db| {
            ran = true;
            db.query_row(
                "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c \
                 WHERE x < 1000000000000) SELECT count(*) FROM c",
                [],
                |row| row.get::<_, i64>(0),
            )
            .inspect_err(|error| {
                if let rusqlite::Error::SqliteFailure(failure, _) = error {
                    sqlite_error = Some(failure.code);
                }
            })
        });
        let _ = sender.send((outcome, started.elapsed(), ran, sqlite_error));
    });
    let (outcome, elapsed, ran, sqlite_error) = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("the scan was not interrupted within 5 s");
    assert!(ran, "the statement never ran");
    assert!(
        matches!(outcome, Err(Error::DeadlineExceeded)),
        "expected DeadlineExceeded, got {outcome:?} after {elapsed:?}"
    );
    assert_eq!(
        sqlite_error,
        Some(rusqlite::ErrorCode::OperationInterrupted),
        "the running SQLite statement must observe the watchdog interrupt"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "scan ran past the bound: {elapsed:?}"
    );
}
