#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Runs on a marked store without its `task_dataset` row, the first look at a half-initialized
//! root, and a root left by an initializer that crashed (store files, no identity, no holder).
use super::{
    harness::require_clean_environment,
    open_race::{LONG, Points, at_least, counting, hold_leases, open_here, parts},
    open_stage::{Env, env, open, private_dir},
    serial_case,
};
use hf_application::ctl::task_run::RunFailure;
use hf_domain::ctl::inspect::InspectReason;
use hf_storage::{Limits, Store};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    rc::Rc,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

/// Both cases of a marked store without a dataset row, on the caller's admission.
pub(super) fn rowless_cases(env: &Env) {
    a_marked_store_with_no_dataset_row_gets_it_from_the_run(env);
    a_marked_store_that_never_gets_a_dataset_row_is_opened_at_once(env);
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

/// The run inserts the missing row itself and proceeds, without waiting.
fn a_marked_store_with_no_dataset_row_gets_it_from_the_run(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_marked_store_with_no_dataset_row_gets_it_from_the_run");
    let store = rowless_store(&root);
    assert!(!store.task_dataset_present(Instant::now() + LONG).unwrap());
    let shared = parts(env);
    let started = Instant::now();
    let finished = open_here(&shared, &root, LONG, Rc::new(|_| {}));
    assert!(finished.as_ref().is_ok_and(|ready| *ready), "{finished:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the run waited for a row it can insert"
    );
    assert!(store.task_dataset_present(Instant::now() + LONG).unwrap());
}

/// With a short cutoff the outcome is the same: the row is inserted, never `state_busy`.
fn a_marked_store_that_never_gets_a_dataset_row_is_opened_at_once(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_marked_store_that_never_gets_a_dataset_row_is_opened_at_once");
    let _store = rowless_store(&root);
    let store = open(env, &root, Duration::from_millis(400)).unwrap_or_else(|f| panic!("{f:?}"));
    assert!(store.task_dataset_present(Instant::now() + LONG).unwrap());
    // Reads see the row too.
    let candidates = super::harness::open_reader(&root)
        .runtime_mutation_candidates(
            &hf_interfaces::task_runtime::CanonicalLaunchValidator,
            64,
            Instant::now() + LONG,
        )
        .unwrap();
    assert!(candidates.is_empty());
}

/// A run whose first look at the root already finds it half-initialized (another run holds both
/// leases and has written some files) waits for that run instead of refusing
/// `unmarked_nonempty`. A refusal that a write still in progress can explain is final only once
/// `store.lock` can be taken (`dispatch_open::probe_initializer`), on the first pass as on every
/// later one, whether or not a `Busy` was seen before. The plan's S1 test (b) wants such a run to
/// wait.
#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_root_already_partly_written_when_the_run_first_looks_is_waited_for() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::open_wait::a_root_already_partly_written_when_the_run_first_looks_is_waited_for",
    );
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
    crashed_initializer_cases(&env);
}

/// The files of an initializer that died before it wrote an identity, with no live holder.
fn crashed_initializer(root: &Path, locks: bool) {
    private_dir(root);
    if locks {
        for name in ["store.lock", "io.lock"] {
            fs::write(root.join(name), b"").unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    fs::write(root.join("store.sqlite3"), b"").unwrap();
}
fn listing(root: &Path) -> Vec<String> {
    let mut found: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    found
}
fn assert_unmarked_nonempty(finished: Result<bool, RunFailure>) {
    match finished {
        Err(RunFailure::State(inspection)) => {
            assert_eq!(inspection.reason, InspectReason::UnmarkedNonempty);
        }
        other => panic!("expected the unmarked_nonempty refusal, got {other:?}"),
    }
}

/// A root left by an initializer that crashed (store files, no identity, no live holder) is
/// refused promptly, long before the cutoff, and nothing is created. Run from the first-look
/// test, so one admission (seconds) serves every case.
///
/// * with no `store.lock` holder no initializer can be active, whether or not the lock files
///   exist: the refusal stands at once;
/// * a `Busy` is seen first (a live holder of both leases), then the holder goes away without
///   finishing: the next pass probes `store.lock`, takes it, and the classification under it
///   is final, not `state_busy` at the cutoff.
fn crashed_initializer_cases(env: &Env) {
    let shared = parts(env);

    for (label, locks) in [("bare", false), ("locks", true)] {
        let root = env.ctx.dir.join(format!("crashed-{label}"));
        crashed_initializer(&root, locks);
        let before = listing(&root);
        let started = Instant::now();
        assert_unmarked_nonempty(open_here(&shared, &root, LONG, Rc::new(|_| {})));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{label}: waited for the cutoff"
        );
        assert_eq!(listing(&root), before, "{label}: nothing is created");
        assert!(fs::read(root.join("store.sqlite3")).unwrap().is_empty());
    }

    let root = env.ctx.dir.join("crashed-after-busy");
    private_dir(&root);
    fs::write(root.join("store.sqlite3"), b"").unwrap();
    let guards = hold_leases(&root);
    let before = listing(&root);
    let points = Arc::new(Points::default());
    thread::scope(|scope| {
        let run = scope.spawn(|| open_here(&shared, &root, LONG, counting(points.clone())));
        // The run has seen the holder (`Busy`) and is passing again.
        at_least(&points.classify, 2);
        assert!(
            !run.is_finished(),
            "the run refused while the holder was live"
        );
        let released = Instant::now();
        drop(guards);
        let finished = run.join().unwrap();
        assert!(
            released.elapsed() < Duration::from_secs(10),
            "waited for the cutoff"
        );
        assert_unmarked_nonempty(finished);
    });
    assert_eq!(listing(&root), before, "nothing is created");
    assert!(fs::read(root.join("store.sqlite3")).unwrap().is_empty());
}
