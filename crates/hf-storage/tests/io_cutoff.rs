#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `WriterOptions::with_io_cutoff`: the open and every commit of a handle retry a busy
//! `io.lock` before any effect until the cutoff, whatever the operation's own deadline, and
//! report `Busy` at the cutoff. Without a cutoff the open is a single attempt. Holders are
//! synchronized by the lease counters, not by sleeps.
mod common;
use common::{
    Fixture, default_limits,
    lease::{CountingLease, IoEvent, lease_port},
};
use hf_application::lease::{LeaseGuard, LeaseMode, LeasePort};
use hf_storage::{Error, Mutation, Store, WriterOptions};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(20);
const CUTOFF: Duration = Duration::from_millis(300);

fn initialized(scratch: &Fixture) -> PathBuf {
    let root = scratch.path().join("store");
    drop(
        Store::initialize_fixture(&root, default_limits(), Instant::now() + WAIT, lease_port())
            .unwrap(),
    );
    root
}
fn hold(root: &Path) -> Box<dyn LeaseGuard> {
    lease_port()
        .acquire(
            &root.join("io.lock"),
            LeaseMode::Exclusive,
            false,
            Instant::now() + WAIT,
        )
        .unwrap()
}
fn open(
    root: &Path,
    lease: &Arc<CountingLease>,
    options: WriterOptions,
) -> hf_storage::Result<Store> {
    let port: Arc<dyn LeasePort> = lease.clone();
    Store::open_with(root, default_limits(), Instant::now() + WAIT, port, options)
}
fn put(store: &Store, until: Instant) -> hf_storage::Result<()> {
    store.apply_batch(
        &[Mutation::Put {
            key: "k".into(),
            value: vec![7; 8],
        }],
        until,
    )
}
fn sequence(root: &Path) -> i64 {
    common::raw_connection(root.join("store.sqlite3"))
        .query_row("SELECT value FROM commit_sequence", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn an_open_with_a_cutoff_waits_out_a_briefly_held_io_lock() {
    let scratch = Fixture::new();
    let root = initialized(&scratch);
    let lease = CountingLease::new();
    let events = lease.events();
    let holder = hold(&root);
    std::thread::scope(|scope| {
        let options = WriterOptions::suppressed().with_io_cutoff(Instant::now() + WAIT);
        let opened = scope.spawn(|| open(&root, &lease, options).map(drop));
        assert_eq!(events.recv_timeout(WAIT), Ok(IoEvent::Busy));
        drop(holder);
        opened.join().unwrap().unwrap();
    });
    assert!(lease.busy() >= 1);
}

#[test]
fn an_open_with_a_cutoff_is_busy_at_the_cutoff_when_the_lock_outlasts_it() {
    let scratch = Fixture::new();
    let root = initialized(&scratch);
    let lease = CountingLease::new();
    let holder = hold(&root);
    let started = Instant::now();
    // The operation's own deadline is far: only the cutoff ends the wait.
    let options = WriterOptions::suppressed().with_io_cutoff(started + CUTOFF);
    let result = open(&root, &lease, options);
    assert!(matches!(result, Err(Error::Busy)), "{:?}", result.err());
    assert!(started.elapsed() >= CUTOFF - Duration::from_millis(50));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "bounded by the cutoff"
    );
    assert!(lease.busy() >= 2, "it polled: {}", lease.busy());
    drop(holder);
}

#[test]
fn an_open_without_a_cutoff_is_a_single_attempt() {
    let scratch = Fixture::new();
    let root = initialized(&scratch);
    let lease = CountingLease::new();
    let holder = hold(&root);
    let result = open(&root, &lease, WriterOptions::suppressed());
    assert!(matches!(result, Err(Error::Busy)), "{:?}", result.err());
    assert_eq!((lease.attempts(), lease.busy()), (1, 1));
    drop(holder);
}

#[test]
fn an_expired_cutoff_still_makes_the_first_attempt() {
    let scratch = Fixture::new();
    let root = initialized(&scratch);
    let lease = CountingLease::new();
    let options = WriterOptions::suppressed().with_io_cutoff(Instant::now());
    open(&root, &lease, options).unwrap();
    assert_eq!(lease.attempts(), 1);
}

#[test]
fn a_commit_with_a_cutoff_waits_out_a_briefly_held_io_lock() {
    let scratch = Fixture::new();
    let root = initialized(&scratch);
    let lease = CountingLease::new();
    let options = WriterOptions::suppressed().with_io_cutoff(Instant::now() + WAIT);
    let store = open(&root, &lease, options).unwrap();
    let before = sequence(&root);
    let events = lease.events();
    let holder = hold(&root);
    std::thread::scope(|scope| {
        let commit = scope.spawn(|| put(&store, Instant::now() + WAIT));
        assert_eq!(events.recv_timeout(WAIT), Ok(IoEvent::Busy));
        drop(holder);
        commit.join().unwrap().unwrap();
    });
    assert_eq!(sequence(&root), before + 1);
}

#[test]
fn a_commit_with_a_cutoff_is_busy_at_the_cutoff_and_records_nothing() {
    let scratch = Fixture::new();
    let root = initialized(&scratch);
    let lease = CountingLease::new();
    let started = Instant::now();
    let options = WriterOptions::suppressed().with_io_cutoff(started + Duration::from_secs(2));
    let store = open(&root, &lease, options).unwrap();
    let before = sequence(&root);
    let holder = hold(&root);
    // The deadline is far; the cutoff, measured from the open, is not.
    let result = put(&store, started + WAIT);
    assert!(matches!(result, Err(Error::Busy)), "{result:?}");
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "bounded by the cutoff"
    );
    drop(holder);
    assert_eq!(sequence(&root), before, "nothing recorded");
}
