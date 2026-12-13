#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `Store::register_artifact` commit behaviour: duplicates at the cap, concurrent identical
//! requests, deadline exhaustion, a publication failure before the commit, and a watermark
//! failure around it. None of the failure paths replays or leaves a partial write.
mod artifact_writer_support;
mod common;
mod fixture_support;
mod task_writer_support;
use artifact_writer_support::{
    added, item, items, manifest, nth_item, refused, register, register_guarded, state, usual,
};
use fixture_support::{A, World, tid, world, world_with_options};
use hf_application::durability::FlushPort;
use hf_storage::{Error, Registered, Registrant, WriterOptions};
use std::{
    cell::Cell,
    fs::File,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use task_writer_support::{published, put, running};

const CALLER: Registrant = Registrant::Caller;

/// Counts flushes; the first `ok_until` succeed and every later one fails.
#[derive(Debug)]
struct Flaky {
    seen: AtomicUsize,
    ok_until: AtomicUsize,
}
impl Flaky {
    fn fail_after(&self, more: usize) {
        self.ok_until
            .store(self.seen.load(Ordering::SeqCst) + more, Ordering::SeqCst);
    }
}
impl FlushPort for Flaky {
    fn flush(&self, _: &File) -> std::io::Result<()> {
        let number = self.seen.fetch_add(1, Ordering::SeqCst) + 1;
        if number <= self.ok_until.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(std::io::Error::other("injected flush failure"))
        }
    }
}

fn flaky_world() -> (World, Arc<Flaky>) {
    let port = Arc::new(Flaky {
        seen: AtomicUsize::new(0),
        ok_until: AtomicUsize::new(usize::MAX),
    });
    let w = world_with_options(WriterOptions::suppressed().with_flush(port.clone()));
    (w, port)
}

#[test]
fn a_duplicate_at_the_cap_succeeds_and_a_changed_observation_at_the_cap_refuses() {
    let w = world();
    put(&w, &running(A));
    for n in 0..100 {
        added(&w, A, &nth_item(n), usual(), CALLER);
    }
    let before = state(&w, A);
    let again = nth_item(42);
    let Registered::Existing(found) = register(&w, A, &again, usual(), CALLER).unwrap() else {
        panic!("expected a duplicate");
    };
    assert_eq!(found.artifact_id, "a42");
    assert_eq!(state(&w, A), before, "no revision change, no publication");
    let mut changed = nth_item(42);
    changed.registered.size += 1;
    refused(
        &w,
        A,
        || register(&w, A, &changed, usual(), CALLER),
        |e| matches!(e, Error::LimitExceeded),
    );
}

#[test]
fn concurrent_identical_requests_store_one_item_and_publish_once() {
    let w = world();
    put(&w, &running(A));
    let before = published(&w);
    let outcomes: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|n| {
                let w = &w;
                scope.spawn(move || {
                    let request = item(&format!("id-{n}"), "/p/same");
                    loop {
                        match register(w, A, &request, usual(), CALLER) {
                            Err(Error::Busy) => std::thread::sleep(Duration::from_millis(1)),
                            outcome => break outcome,
                        }
                    }
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let added = outcomes
        .iter()
        .filter(|o| matches!(o, Ok(Registered::Added)))
        .count();
    let existing = outcomes
        .iter()
        .filter(|o| matches!(o, Ok(Registered::Existing(_))))
        .count();
    assert_eq!((added, existing), (1, 3), "{outcomes:?}");
    assert_eq!(items(&w, A).len(), 1);
    let after = published(&w);
    assert_eq!((after.1, after.2), (before.1 + 1, before.2 + 1));
}

#[test]
fn an_exhausted_deadline_leaves_no_mutation() {
    let w = world();
    put(&w, &running(A));
    let before = state(&w, A);
    let error = w
        .store
        .register_artifact(
            &tid(A),
            &item("a", "/p/a"),
            usual(),
            CALLER,
            None,
            Instant::now(),
        )
        .unwrap_err();
    assert!(
        matches!(error, Error::DeadlineExceeded | Error::Busy),
        "{error:?}"
    );
    assert_eq!(state(&w, A), before);
    // A deadline that passes while the guard runs rolls the write back.
    let calls = Cell::new(0);
    let slow = |_: &hf_storage::TaskSnapshot<'_>| {
        calls.set(calls.get() + 1);
        std::thread::sleep(Duration::from_millis(600));
        Ok(())
    };
    let error = w
        .store
        .register_artifact(
            &tid(A),
            &item("a", "/p/a"),
            usual(),
            CALLER,
            Some(&slow),
            Instant::now() + Duration::from_millis(400),
        )
        .unwrap_err();
    assert!(matches!(error, Error::DeadlineExceeded), "{error:?}");
    assert_eq!((calls.get(), state(&w, A)), (1, before));
    added(&w, A, &item("a", "/p/a"), usual(), CALLER);
}

#[test]
fn a_publication_failure_before_the_commit_rolls_back_the_item() {
    let w = world();
    put(&w, &running(A));
    let before = state(&w, A);
    w.raw()
        .execute_batch(
            "CREATE TRIGGER reject_watch BEFORE UPDATE ON task_watch_meta
             BEGIN SELECT RAISE(ABORT, 'injected publication failure'); END;",
        )
        .unwrap();
    let error = register(&w, A, &item("a", "/p/a"), usual(), CALLER).unwrap_err();
    assert!(matches!(error, Error::Sqlite(_)), "{error:?}");
    assert_eq!(state(&w, A), before);
    assert_eq!(manifest(&w, A), "NONE");
    w.raw().execute_batch("DROP TRIGGER reject_watch;").unwrap();
    added(&w, A, &item("a", "/p/a"), usual(), CALLER);
}

#[test]
fn a_watermark_failure_after_the_commit_is_unknown_keeps_the_item_and_is_never_replayed() {
    let (w, port) = flaky_world();
    put(&w, &running(A));
    // The pre-commit flush succeeds; the post-commit watermark flush fails.
    port.fail_after(1);
    let guard_runs = Cell::new(0);
    let counting = |_: &hf_storage::TaskSnapshot<'_>| {
        guard_runs.set(guard_runs.get() + 1);
        Ok(())
    };
    let request = item("a", "/p/a");
    let error = register_guarded(&w, A, &request, CALLER, &counting).unwrap_err();
    assert!(matches!(error, Error::CommitOutcomeUnknown), "{error:?}");
    assert_eq!(guard_runs.get(), 1, "nothing is replayed");
    assert_eq!(
        items(&w, A).len(),
        1,
        "the commit is durable in the database"
    );
    // The handle takes no further write until it is reopened.
    let refused = register_guarded(&w, A, &item("b", "/p/b"), CALLER, &counting).unwrap_err();
    assert!(matches!(refused, Error::WatermarkUnrecorded), "{refused:?}");
    assert_eq!((guard_runs.get(), items(&w, A).len()), (1, 1));
}

#[test]
fn a_failed_pre_commit_flush_runs_no_guard_and_commits_nothing() {
    let (w, port) = flaky_world();
    put(&w, &running(A));
    let before = state(&w, A);
    port.fail_after(0);
    let guard_runs = Cell::new(0);
    let counting = |_: &hf_storage::TaskSnapshot<'_>| {
        guard_runs.set(guard_runs.get() + 1);
        Ok(())
    };
    let error = register_guarded(&w, A, &item("a", "/p/a"), CALLER, &counting).unwrap_err();
    assert!(matches!(error, Error::WatermarkUnrecorded), "{error:?}");
    assert_eq!((guard_runs.get(), state(&w, A)), (0, before));
}
