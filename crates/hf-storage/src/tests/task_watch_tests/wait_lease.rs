#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! What a watch's shared `store.lock` lease does to other parties while it waits, and what
//! lease contention does to the watch itself.
use super::support::*;
use crate::{Error, Limits, MaintenanceSession, SessionRequest, Store, WriterOptions};
use hf_application::{
    ctl::state_recover::RecoveryFsPort,
    task_watch::{TaskWatchPort, WatchError},
};
use hf_domain::{capture::FileIdentity, task_watch::WatchState};
use std::{
    fs,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

struct TestFs;
impl RecoveryFsPort for TestFs {
    fn create_lock(&self, root: &Path, name: &str) -> std::io::Result<bool> {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join(name))
        {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    }
    fn free_space(&self, _: &Path) -> std::io::Result<u64> {
        Ok(u64::MAX)
    }
}

fn id(path: &Path) -> FileIdentity {
    let metadata = fs::symlink_metadata(path).unwrap();
    FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

/// The exclusive acquisition state recovery makes, retried until `budget` runs out.
pub(super) fn exclusive(root: &Path, budget: Duration) -> crate::Result<MaintenanceSession> {
    let request = SessionRequest {
        root_identity: id(root),
        lock_identity: Some(id(&root.join("store.lock"))),
    };
    let leases = crate::tests::lease::lease_port();
    MaintenanceSession::acquire_within(root, &request, Arc::new(TestFs), leases, budget)
}

pub(super) fn writer(fixture: &Fixture) -> Arc<Mutex<Store>> {
    let store = Store::open_with(
        fixture.root(),
        Limits::default(),
        deadline(),
        crate::tests::lease::lease_port(),
        WriterOptions::suppressed(),
    )
    .unwrap();
    Arc::new(Mutex::new(store))
}

#[test]
fn exclusive_recovery_reports_busy_while_a_watch_waits_and_succeeds_after() {
    let fixture = Fixture::new("lease-exclusive");
    drop(fixture.initialize());
    let baseline = watch(&fixture.root(), Clock::default())
        .execute(&request(None, 0), deadline())
        .unwrap()
        .cursor
        .unwrap();
    let outcome = Arc::new(Mutex::new(None));
    let clock = Clock::default();
    let (root, seen) = (fixture.root(), outcome.clone());
    clock.on_wait(move || {
        let budget = Duration::from_millis(150);
        let started = Instant::now();
        let result = exclusive(&root, budget).map(|_| ());
        *seen.lock().unwrap() = Some((result, started.elapsed()));
    });
    let result = watch(&fixture.root(), clock)
        .execute(&request(Some(baseline), 2), deadline())
        .unwrap();
    assert_eq!(result.state, WatchState::Timeout);
    let (acquired, elapsed) = outcome.lock().unwrap().take().expect("the wait ran");
    assert!(matches!(acquired, Err(Error::Busy)), "{acquired:?}");
    assert!(
        elapsed >= Duration::from_millis(100),
        "retried until its own deadline, not at once: {elapsed:?}"
    );
    assert!(exclusive(&fixture.root(), Duration::from_millis(150)).is_ok());
}

#[test]
fn passive_checkpoints_complete_between_polls_and_the_log_stays_bounded() {
    let fixture = Fixture::new("lease-checkpoint");
    drop(fixture.initialize());
    let writer = writer(&fixture);
    let baseline = watch(&fixture.root(), Clock::default())
        .execute(&request(None, 0), deadline())
        .unwrap()
        .cursor
        .unwrap();
    let rounds = Arc::new(Mutex::new(Vec::new()));
    let clock = Clock::default();
    let (actor, seen) = (writer.clone(), rounds.clone());
    clock.on_wait(move || {
        let store = actor.lock().unwrap();
        for round in 0..4u8 {
            for commit in 0..5u8 {
                publish(&store, &[("during-wait", &[round, commit])]);
            }
            seen.lock()
                .unwrap()
                .push(store.checkpoint_passive(deadline()).unwrap());
        }
    });
    let result = watch(&fixture.root(), clock)
        .execute(&request(Some(baseline), 2), deadline())
        .unwrap();
    assert_eq!(result.state, WatchState::Changed);
    let rounds = rounds.lock().unwrap();
    assert_eq!(rounds.len(), 4);
    for round in rounds.iter() {
        assert!(round.checkpointed_frames > 0, "{round:?}");
        // A read transaction held across the wait would pin the log and leave it incomplete.
        assert!(round.complete, "{round:?}");
    }
    let first = rounds[0].log_frames;
    assert!(
        rounds.iter().all(|round| round.log_frames <= first),
        "the log restarts after each checkpoint instead of growing: {rounds:?}"
    );
}

#[test]
fn lease_contention_while_qualifying_retries_until_the_lease_is_free() {
    let fixture = Fixture::new("lease-qualify-retry");
    drop(fixture.initialize());
    let held = Arc::new(Mutex::new(Some(
        exclusive(&fixture.root(), Duration::from_millis(150)).unwrap(),
    )));
    let clock = Clock::default();
    let release = held.clone();
    clock.on_wait(move || drop(release.lock().unwrap().take()));
    let result = watch(&fixture.root(), clock.clone())
        .execute(&request(None, 0), deadline())
        .unwrap();
    assert_eq!(result.state, WatchState::Baseline);
    assert!(clock.waits() >= 1, "contention was waited out, not ignored");
}

#[test]
fn lease_contention_through_the_setup_deadline_is_state_busy() {
    let fixture = Fixture::new("lease-qualify-busy");
    drop(fixture.initialize());
    let _held = exclusive(&fixture.root(), Duration::from_millis(150)).unwrap();
    let clock = Clock::default();
    let error = watch(&fixture.root(), clock.clone())
        .execute(&request(None, 0), deadline())
        .unwrap_err();
    assert_eq!(error, WatchError::StateBusy);
    assert!(clock.waits() > 1, "it retried before giving up");
}
