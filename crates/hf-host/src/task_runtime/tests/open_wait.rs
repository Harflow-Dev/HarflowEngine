#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Runs that wait for a marked store to get its `task_dataset` row, and the reproduction of a
//! defect in the first look at a half-initialized root.
use super::{
    harness::require_clean_environment,
    open_race::{LONG, Points, at_least, counting, hold_leases, open_here, parts},
    open_stage::{Env, env, open, private_dir, refusal},
    serial_case,
};
use hf_application::ctl::task_run::RunFailure;
use hf_storage::{Limits, Store};
use std::{
    fs,
    path::Path,
    rc::Rc,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

/// Both cases of a marked store without a dataset row, on the caller's admission.
pub(super) fn rowless_cases(env: &Env) {
    a_marked_store_with_no_dataset_row_is_waited_for_and_then_opened(env);
    a_marked_store_that_never_gets_a_dataset_row_is_busy(env);
}

/// A marked store that has no `task_dataset` row yet: a fixture store.
fn rowless_store(root: &Path) -> Store {
    Store::initialize_fixture(
        root,
        Limits::default(),
        Instant::now() + Duration::from_secs(10),
        hf_platform::lease::shared(),
    )
    .unwrap()
}

fn a_marked_store_with_no_dataset_row_is_waited_for_and_then_opened(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_marked_store_with_no_dataset_row_is_waited_for_and_then_opened");
    let store = rowless_store(&root);
    assert!(!store.task_dataset_present(Instant::now() + LONG).unwrap());
    let shared = parts(env);
    let points = Arc::new(Points::default());
    thread::scope(|scope| {
        let b = scope.spawn(|| open_here(&shared, &root, LONG, counting(points.clone())));
        at_least(&points.after_open, 3);
        assert!(!b.is_finished(), "B waits for the row");
        // A inserts the row; B's retries may hold a lease for a moment, so A retries a busy write.
        let fixture = hf_storage::TaskFixture {
            rows: Vec::new(),
            launches: Vec::new(),
            coverage: hf_domain::task_read::Coverage {
                discovery_complete: true,
                ownership_complete: true,
                source_complete: true,
            },
        };
        loop {
            match store.replace_task_fixture(&fixture, Instant::now() + LONG) {
                Err(hf_storage::Error::Busy) => thread::sleep(Duration::from_millis(5)),
                other => break other.unwrap(),
            }
        }
        let finished = b.join().unwrap();
        assert!(finished.as_ref().is_ok_and(|ready| *ready), "{finished:?}");
    });
}

fn a_marked_store_that_never_gets_a_dataset_row_is_busy(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_marked_store_that_never_gets_a_dataset_row_is_busy");
    let _store = rowless_store(&root);
    let failure = refusal(open(env, &root, Duration::from_millis(400)));
    assert!(matches!(failure, RunFailure::Busy(_)), "{failure:?}");
    // Reads keep their benign behaviour on the same root: an empty store, no refusal.
    let candidates = super::harness::open_reader(&root)
        .runtime_mutation_candidates(
            &hf_interfaces::task_runtime::CanonicalLaunchValidator,
            64,
            Instant::now() + LONG,
        )
        .unwrap();
    assert!(candidates.is_empty());
}

/// Reproduces a defect found by running two real `run`s on one empty root: a run whose first
/// look at the root already finds it half-initialized (the other run holds both leases and has
/// written some files) refuses `unmarked_nonempty`, because the refusal is withheld only after
/// a `Busy` was seen (`dispatch_open::step`). The plan's S1 test (b) wants such a run to wait.
#[test]
fn a_root_already_partly_written_when_the_run_first_looks_is_waited_for() {
    let _serial = serial_case();
    require_clean_environment();
    let env = env("race-first-look");
    let root = env.ctx.root();
    private_dir(&root);
    let guards = hold_leases(&root);
    fs::write(root.join("store.sqlite3"), b"").unwrap();
    let shared = parts(&env);
    thread::scope(|scope| {
        let b = scope.spawn(|| open_here(&shared, &root, LONG, Rc::new(|_| {})));
        thread::sleep(Duration::from_millis(500));
        let waiting = !b.is_finished();
        // Let the holder finish its work: clear its files and release the leases.
        fs::remove_file(root.join("store.sqlite3")).unwrap();
        drop(guards);
        let result = b.join().unwrap();
        assert!(
            waiting,
            "B refused a root that is only mid-initialization: {:?}",
            result.as_ref().err()
        );
        assert!(result.unwrap());
    });
}
