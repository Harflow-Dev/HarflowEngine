#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The deadline bound on a runaway scan statement.
use crate::{Error, scan};
use rusqlite::Connection;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[test]
fn bounded_scan_interrupts_a_runaway_statement_at_the_deadline() {
    let ran = std::sync::Arc::new(AtomicBool::new(false));
    let flag = ran.clone();
    let (sender, receiver) = mpsc::channel();
    // Without the watchdog the statement never ends: wait on a helper thread instead.
    std::thread::spawn(move || {
        let connection = Connection::open_in_memory().unwrap();
        let started = Instant::now();
        let outcome = scan::bounded(&connection, started + Duration::from_millis(50), |db| {
            flag.store(true, Ordering::SeqCst);
            db.query_row(
                "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c \
                 WHERE x < 1000000000000) SELECT count(*) FROM c",
                [],
                |row| row.get::<_, i64>(0),
            )
        });
        let _ = sender.send((outcome, started.elapsed()));
    });
    let (outcome, elapsed) = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("the scan was not interrupted within 5 s");
    assert!(ran.load(Ordering::SeqCst), "the statement never ran");
    assert!(
        matches!(outcome, Err(Error::DeadlineExceeded)),
        "expected DeadlineExceeded, got {outcome:?} after {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "scan ran past the bound: {elapsed:?}"
    );
}
