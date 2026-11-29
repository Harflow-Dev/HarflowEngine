#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! One operation deadline, computed before setup, bounds setup and wait together.
use super::poll_retry::{Lagged, session};
use super::support::*;
use super::wait_lease::exclusive;
use hf_application::task_watch::{TaskWatchPort, WatchControl, WatchError};
use hf_domain::task_watch::WatchState;
use std::time::Duration;

/// Setup spends about 0.8 s waiting for an exclusive holder, then every poll is retried. The
/// operation ends at `start + wait + 2 s` of the ORIGINAL start, not 1.3 s later.
#[test]
fn time_spent_in_qualification_does_not_extend_the_operation() {
    let fixture = Fixture::new("operation-deadline");
    drop(fixture.initialize());
    let cursor = watch(&fixture.root(), Clock::default())
        .execute(&request(None, 0), deadline())
        .unwrap()
        .cursor
        .unwrap();
    let held = exclusive(&fixture.root(), Duration::from_millis(150)).unwrap();
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        drop(held);
    });
    let control = Lagged::new(None);
    let started = control.now();
    // Not binding: the operation deadline is start + 1 + 2 s.
    let caller = started + Duration::from_secs(60);
    let outcome = session(&fixture, control.clone()).execute(&request(Some(cursor), 1), caller);
    holder.join().unwrap();
    assert_eq!(outcome, Err(WatchError::DeadlineExceeded));
    let elapsed = control.now() - started;
    assert!(
        elapsed >= Duration::from_secs(3),
        "ended before start + wait + 2 s, or setup failed before the holder released: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_millis(3400),
        "ended after start + wait + 2 s (setup time extended the operation), or the holder outlasted setup: {elapsed:?}"
    );
}

#[test]
fn an_open_watch_is_a_session_preserving_watch_port_that_takes_the_deadline_as_given() {
    let fixture = Fixture::new("open-as-port");
    drop(fixture.initialize());
    let session = watch(&fixture.root(), Clock::default());
    let open = session.open(deadline()).unwrap().unwrap();
    let port: &dyn TaskWatchPort = &open;
    let first = port.execute(&request(None, 0), deadline()).unwrap();
    assert_eq!(first.state, WatchState::Baseline);
    let again = port
        .execute(&request(first.cursor.clone(), 0), deadline())
        .unwrap();
    assert_eq!(again.state, WatchState::Timeout);
    // The deadline is the operation deadline; an expired one ends the call before any read.
    let clock = Clock::default();
    let past = clock.now() - Duration::from_secs(1);
    assert_eq!(
        port.execute(&request(None, 0), past),
        Err(WatchError::DeadlineExceeded)
    );
}
