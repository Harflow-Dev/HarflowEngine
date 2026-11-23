#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `Store::ensure_task_dataset`: the idempotent publication of the empty `task_dataset` row,
//! shared by the initializer and by a run that finds a marked store without the row. Racing
//! callers leave exactly one row, and the loser is a no-op that advances no commit sequence.
mod common;
use common::{Fixture, default_limits, lease::lease_port};
use hf_application::lease::{LeaseError, LeaseGuard, LeaseMode, LeasePort};
use hf_storage::{Store, WriterOptions};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(20);

fn later() -> Instant {
    Instant::now() + WAIT
}
/// A marked store with no `task_dataset` row.
fn rowless(scratch: &Fixture) -> (PathBuf, Store) {
    let root = scratch.path().join("store");
    let store = Store::initialize_fixture(&root, default_limits(), later(), lease_port()).unwrap();
    (root, store)
}
fn rows(root: &Path) -> i64 {
    common::raw_connection(root.join("store.sqlite3"))
        .query_row("SELECT count(*) FROM task_dataset", [], |row| row.get(0))
        .unwrap()
}
fn sequence(root: &Path) -> i64 {
    common::raw_connection(root.join("store.sqlite3"))
        .query_row("SELECT value FROM commit_sequence", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn ensuring_the_row_twice_leaves_one_row_and_the_second_call_advances_nothing() {
    let scratch = Fixture::new();
    let (root, store) = rowless(&scratch);
    assert_eq!(rows(&root), 0);
    assert!(!store.task_dataset_present(later()).unwrap());
    let start = sequence(&root);

    store.ensure_task_dataset(later()).unwrap();
    assert_eq!(rows(&root), 1);
    assert!(store.task_dataset_present(later()).unwrap());
    let published = sequence(&root);
    assert!(published > start, "the first call is a commit");

    for _ in 0..2 {
        store.ensure_task_dataset(later()).unwrap();
        assert_eq!(rows(&root), 1, "still one row");
        assert_eq!(
            sequence(&root),
            published,
            "a no-op advances no commit sequence"
        );
    }
}

#[test]
fn an_initializer_whose_row_commit_is_delayed_past_a_runs_insert_still_returns_its_store() {
    let scratch = Fixture::new();
    let root = scratch.path().join("store");
    let (paused_tx, paused) = mpsc::channel();
    let (go, resume) = mpsc::channel();
    let gate = Arc::new(PauseAtRowCommit {
        inner: lease_port(),
        exclusive_io: AtomicUsize::new(0),
        paused: Mutex::new(paused_tx),
        resume: Mutex::new(resume),
    });
    let (store, run_sequence) = std::thread::scope(|scope| {
        let initializer = scope.spawn(|| {
            Store::initialize_runtime(
                &root,
                default_limits(),
                later(),
                gate.clone(),
                WriterOptions::suppressed(),
            )
        });
        paused
            .recv_timeout(WAIT)
            .expect("the initializer reached its row commit");
        // The initializer has created the store files and is about to commit the row. A run
        // finds the marked store without it and publishes it.
        assert_eq!(rows(&root), 0, "the row commit is still pending");
        let run = Store::open_with(
            &root,
            default_limits(),
            later(),
            lease_port(),
            WriterOptions::suppressed().with_io_cutoff(later()),
        )
        .unwrap();
        run.ensure_task_dataset(later()).unwrap();
        assert_eq!(rows(&root), 1);
        let run_sequence = sequence(&root);
        go.send(()).unwrap();
        (initializer.join().unwrap(), run_sequence)
    });
    let store = store.expect("the initializer is not failed by the run's row");
    assert!(store.task_dataset_present(later()).unwrap());
    assert_eq!(rows(&root), 1, "exactly one row");
    assert_eq!(
        sequence(&root),
        run_sequence,
        "the initializer's attempt advanced nothing"
    );
}

#[test]
fn two_callers_racing_to_publish_the_row_leave_exactly_one() {
    for round in 0..20 {
        let scratch = Fixture::new();
        let (root, fixture) = rowless(&scratch);
        drop(fixture);
        let start = sequence(&root);
        // Polling handles: the loser of the `io.lock` race waits instead of failing `Busy`.
        let open = || {
            let options = WriterOptions::suppressed().with_io_cutoff(later());
            Store::open_with(&root, default_limits(), later(), lease_port(), options).unwrap()
        };
        let (first, second) = (open(), open());
        let barrier = Barrier::new(2);
        std::thread::scope(|scope| {
            for store in [&first, &second] {
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    store.ensure_task_dataset(later()).unwrap();
                });
            }
        });
        assert_eq!(rows(&root), 1, "round {round}");
        assert_eq!(sequence(&root), start + 1, "round {round}: one commit");
    }
}

/// Delegates to a file lease; the third exclusive `io.lock` request (the first creates the
/// store files, the second is the open's, the third is the commit of the row) announces
/// itself and waits until released.
struct PauseAtRowCommit {
    inner: Arc<dyn LeasePort>,
    exclusive_io: AtomicUsize,
    paused: Mutex<mpsc::Sender<()>>,
    resume: Mutex<mpsc::Receiver<()>>,
}
impl LeasePort for PauseAtRowCommit {
    fn acquire(
        &self,
        path: &Path,
        mode: LeaseMode,
        create: bool,
        deadline: Instant,
    ) -> Result<Box<dyn LeaseGuard>, LeaseError> {
        if mode == LeaseMode::Exclusive
            && path.ends_with("io.lock")
            && self.exclusive_io.fetch_add(1, Ordering::SeqCst) + 1 == 3
        {
            self.paused.lock().unwrap().send(()).unwrap();
            self.resume.lock().unwrap().recv_timeout(WAIT).unwrap();
        }
        self.inner.acquire(path, mode, create, deadline)
    }
}
