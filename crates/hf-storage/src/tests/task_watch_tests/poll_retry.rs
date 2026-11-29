#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Poll retries and the timeout ceiling, driven by controls that read the real clock.
//!
//! `ReadSession::read` checks a poll's admission instant (`control.now() + 50 ms`) against the
//! real `Instant::now()`. A control that lags the real clock therefore makes every poll overrun
//! its budget (`DeadlineExceeded`, which the watch retries) without touching the store.
use super::support::*;
use crate::Limits;
use hf_application::task_watch::{TaskWatchPort, WatchCodecPort, WatchControl, WatchError};
use hf_domain::task_watch::{WatchCursor, WatchState};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const LAG: Duration = Duration::from_millis(300);

/// Reads the real clock minus a lag. `wait_until` sleeps until its own clock reaches the target,
/// records the target, and drops the lag after `release_after` waits when one is given.
#[derive(Clone)]
pub(super) struct Lagged {
    lag: Arc<Mutex<Duration>>,
    waits: Arc<AtomicUsize>,
    targets: Arc<Mutex<Vec<Instant>>>,
    armed_at: Arc<Mutex<Option<Instant>>>,
    release_after: Option<usize>,
}
impl Lagged {
    pub(super) fn new(release_after: Option<usize>) -> Self {
        Self {
            lag: Arc::new(Mutex::new(LAG)),
            waits: Arc::new(AtomicUsize::new(0)),
            targets: Arc::new(Mutex::new(Vec::new())),
            armed_at: Arc::new(Mutex::new(None)),
            release_after,
        }
    }
    fn waits(&self) -> usize {
        self.waits.load(Ordering::SeqCst)
    }
    fn latest_target(&self) -> Option<Instant> {
        self.targets.lock().unwrap().iter().max().copied()
    }
}
impl WatchControl for Lagged {
    fn now(&self) -> Instant {
        Instant::now() - *self.lag.lock().unwrap()
    }
    fn check(&self) -> Result<(), WatchError> {
        Ok(())
    }
    fn wait_until(&self, target: Instant) -> Result<(), WatchError> {
        self.targets.lock().unwrap().push(target);
        loop {
            let remaining = target.saturating_duration_since(self.now());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(remaining.min(Duration::from_millis(5)));
        }
        let waits = self.waits.fetch_add(1, Ordering::SeqCst) + 1;
        if self.release_after == Some(waits) {
            *self.lag.lock().unwrap() = Duration::ZERO;
        }
        Ok(())
    }
}

/// Records the control-clock time of the cursor decode, which the wait's ceiling follows.
pub(super) struct RecordingCodec(Lagged);
impl WatchCodecPort for RecordingCodec {
    fn decode(&self, raw: &str, expected_root: &str) -> Result<WatchCursor, WatchError> {
        *self.0.armed_at.lock().unwrap() = Some(self.0.now());
        Codec.decode(raw, expected_root)
    }
    fn encode(&self, cursor: &WatchCursor) -> Result<String, WatchError> {
        Codec.encode(cursor)
    }
}

pub(super) fn session(
    fixture: &Fixture,
    control: Lagged,
) -> crate::WatchSession<RecordingCodec, Lagged> {
    crate::WatchSession::new(
        fixture.root(),
        Limits::default(),
        RecordingCodec(control.clone()),
        control,
        crate::tests::lease::lease_port(),
    )
}

fn baseline(fixture: &Fixture) -> String {
    watch(&fixture.root(), Clock::default())
        .execute(&request(None, 0), deadline())
        .unwrap()
        .cursor
        .unwrap()
}

#[test]
fn a_baseline_poll_that_retries_then_succeeds_gives_baseline() {
    let fixture = Fixture::new("retry-baseline");
    drop(fixture.initialize());
    let control = Lagged::new(Some(3));
    let result = session(&fixture, control.clone())
        .execute(&request(None, 0), deadline())
        .unwrap();
    assert_eq!(result.state, WatchState::Baseline);
    assert!(result.cursor.is_some());
    assert!(control.waits() >= 3, "overrun polls were retried");
}

#[test]
fn a_waiting_poll_that_retries_then_succeeds_reports_the_change() {
    let fixture = Fixture::new("retry-changed");
    let writer = fixture.initialize();
    let cursor = baseline(&fixture);
    publish(&writer, &[("retried", b"committed")]);
    let control = Lagged::new(Some(3));
    let result = session(&fixture, control.clone())
        .execute(&request(Some(cursor), 2), deadline())
        .unwrap();
    assert_eq!(result.state, WatchState::Changed);
    assert!(control.waits() >= 3);
}

#[test]
fn retries_that_persist_past_the_ceiling_end_in_deadline_exceeded_never_timeout() {
    let fixture = Fixture::new("retry-ceiling");
    drop(fixture.initialize());
    let cursor = baseline(&fixture);
    let control = Lagged::new(None);
    let started = control.now();
    // Not binding: the operation deadline is `start + wait + 2 s`. The nominal margin between
    // the ceiling and that deadline is 2 s (wait + 2 s setup), reduced by setup time.
    let caller = started + Duration::from_secs(10);
    let outcome = session(&fixture, control.clone()).execute(&request(Some(cursor), 1), caller);
    assert_eq!(outcome, Err(WatchError::DeadlineExceeded));
    assert!(
        control.now() >= started + Duration::from_secs(3),
        "it ended only once the operation deadline was reached"
    );
    // The ceiling is computed shortly after `armed_at`; this assumes decode to the ceiling
    // sample takes under 50 ms. A pause target is a poll's start plus 50 ms, so a target at or
    // beyond `armed_at + 1 s + 2 * POLL` means a poll that began at least one poll interval
    // after any such ceiling was retried.
    let armed_at = control
        .armed_at
        .lock()
        .unwrap()
        .expect("the cursor was decoded");
    let latest = control.latest_target().expect("it retried");
    assert!(
        latest >= armed_at + Duration::from_secs(1) + Duration::from_millis(100),
        "a poll started after the ceiling was still retried"
    );
}

#[test]
fn a_baseline_whose_polls_keep_retrying_is_an_error_never_unavailable() {
    let fixture = Fixture::new("retry-baseline-error");
    drop(fixture.initialize());
    let control = Lagged::new(None);
    let started = control.now();
    // Not binding: the operation deadline is `start + 2 s`.
    let caller = started + Duration::from_secs(10);
    let outcome = session(&fixture, control.clone()).execute(&request(None, 0), caller);
    assert_eq!(outcome, Err(WatchError::DeadlineExceeded));
    assert!(
        control.now() >= started + Duration::from_secs(2),
        "it ended only once the operation deadline was reached"
    );
    assert!(control.waits() > 1);
}

/// Time starts at the real clock and, once armed by the cursor decode, jumps past the ceiling
/// at the fourth `now()` call. After arming the calls are: (1) `execute`'s post-decode `check`,
/// (2) the ceiling base, (3) `sampled`, the first poll's start, and (4) `observe`'s pre-read
/// check, where time jumps. So the first poll starts before the ceiling and every later read
/// sees the time after it.
///
/// The test depends on that order. If the watch reorders or adds `now()` calls, the test fails
/// loudly (a Timeout with no wait, or no Timeout at all) and the threshold must be revisited.
#[derive(Clone)]
struct Straddle {
    now: Arc<Mutex<Instant>>,
    jump: Instant,
    armed: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
    waits: Arc<AtomicUsize>,
}
impl Straddle {
    fn new() -> Self {
        let base = Instant::now();
        Self {
            now: Arc::new(Mutex::new(base)),
            jump: base + Duration::from_millis(1010),
            armed: Arc::new(AtomicUsize::new(0)),
            calls: Arc::new(AtomicUsize::new(0)),
            waits: Arc::new(AtomicUsize::new(0)),
        }
    }
}
impl WatchControl for Straddle {
    fn now(&self) -> Instant {
        let mut now = self.now.lock().unwrap();
        if self.armed.load(Ordering::SeqCst) > 0
            && self.calls.fetch_add(1, Ordering::SeqCst) + 1 >= 4
        {
            *now = (*now).max(self.jump);
        }
        *now
    }
    fn check(&self) -> Result<(), WatchError> {
        Ok(())
    }
    fn wait_until(&self, target: Instant) -> Result<(), WatchError> {
        self.waits.fetch_add(1, Ordering::SeqCst);
        let mut now = self.now.lock().unwrap();
        *now = (*now).max(target);
        Ok(())
    }
}
struct ArmingCodec(Straddle);
impl WatchCodecPort for ArmingCodec {
    fn decode(&self, raw: &str, expected_root: &str) -> Result<WatchCursor, WatchError> {
        self.0.armed.store(1, Ordering::SeqCst);
        Codec.decode(raw, expected_root)
    }
    fn encode(&self, cursor: &WatchCursor) -> Result<String, WatchError> {
        Codec.encode(cursor)
    }
}

#[test]
fn a_successful_poll_that_straddles_the_ceiling_needs_one_more_poll_before_timeout() {
    let fixture = Fixture::new("ceiling-straddle");
    drop(fixture.initialize());
    let cursor = baseline(&fixture);
    let control = Straddle::new();
    let session = crate::WatchSession::new(
        fixture.root(),
        Limits::default(),
        ArmingCodec(control.clone()),
        control.clone(),
        crate::tests::lease::lease_port(),
    );
    let result = session
        .execute(&request(Some(cursor), 1), deadline())
        .unwrap();
    assert_eq!(result.state, WatchState::Timeout);
    assert!(
        control.waits.load(Ordering::SeqCst) >= 1,
        "the poll that started before the ceiling must not itself end the wait"
    );
}
