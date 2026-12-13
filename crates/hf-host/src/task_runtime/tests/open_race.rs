#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Concurrent runs on one root and the cutoff of every wait: a run that finds the root
//! held waits, never refuses a root that is only mid-initialization, and reports
//! `state_busy` (never an unknown outcome) when the root stays unavailable until the
//! launch reserve begins.
use super::caller_source::Scripted;
use super::{
    harness::require_clean_environment,
    open_stage::{Env, env, open, private_dir, refusal, state_root},
    serial_case,
};
use crate::task_runtime::{
    dispatch_failure::LAUNCH_RESERVE,
    dispatch_open::{Open, open_checked},
    dispatch_request::Admitted,
    seams::{self, OpenPoint},
};
use hf_application::{
    ctl::task_run::RunFailure,
    lease::{LeaseGuard, LeaseMode},
};
use hf_domain::ctl::inspect::InspectReason;
use std::{
    fs,
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub(super) const POLL: Duration = Duration::from_millis(10);
pub(super) const LONG: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Points {
    pub(super) classify: AtomicUsize,
    pub(super) under_lease: AtomicUsize,
    pub(super) after_open: AtomicUsize,
}
impl Points {
    pub(super) fn hit(&self, point: OpenPoint) {
        let counter = match point {
            OpenPoint::BeforeClassify => &self.classify,
            OpenPoint::UnderInitLease => &self.under_lease,
            OpenPoint::AfterMarkedOpen => &self.after_open,
        };
        counter.fetch_add(1, Ordering::SeqCst);
    }
}
pub(super) fn at_least(counter: &AtomicUsize, count: usize) {
    let end = Instant::now() + Duration::from_secs(30);
    while counter.load(Ordering::SeqCst) < count {
        assert!(Instant::now() < end, "the run did not reach {count} passes");
        thread::sleep(POLL);
    }
}
/// What a run on another thread reports: the failure, or whether it holds a ready store.
pub(super) type Finished = Result<bool, RunFailure>;
/// The parts of a run that another thread may borrow: the scripted caller and the admission.
pub(super) type Shared<'a> = (&'a Arc<Scripted>, &'a Admitted);

/// Runs the open stage on the current thread with the scripted caller and `points`.
pub(super) fn open_here(
    env: &Shared<'_>,
    root: &Path,
    retry: Duration,
    hook: Rc<seams::OpenHook>,
) -> Finished {
    let _caller = seams::install_caller(env.0.hook());
    let _open = seams::install_open(hook);
    let state = state_root(root);
    let now = Instant::now();
    let store = open_checked(&Open {
        root: &state,
        admitted: env.1,
        deadline: now + LONG,
        cutoff: now + retry,
    })?;
    Ok(store.task_dataset_present(now + LONG).unwrap())
}
pub(super) fn counting(points: Arc<Points>) -> Rc<seams::OpenHook> {
    Rc::new(move |point| points.hit(point))
}
pub(super) fn parts(env: &Env) -> Shared<'_> {
    (&env.ctx.scripted, &env.admitted)
}

/// Both exclusive initialization leases, held by the test as a competing initializer.
pub(super) fn hold_leases(root: &Path) -> Vec<Box<dyn LeaseGuard>> {
    let leases = hf_platform::lease::shared();
    ["store.lock", "io.lock"]
        .iter()
        .map(|name| {
            leases
                .acquire(
                    &root.join(name),
                    LeaseMode::Exclusive,
                    true,
                    Instant::now() + Duration::from_secs(2),
                )
                .unwrap()
        })
        .collect()
}

fn a_run_opens_a_store_that_another_run_holds_open(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_run_opens_a_store_that_another_run_holds_open");
    // A's store, and so its shared claim, stays open while B opens the same root.
    let first = open(env, &root, Duration::from_secs(5)).unwrap_or_else(|f| panic!("{f:?}"));
    let second = open(env, &root, Duration::from_secs(5)).unwrap_or_else(|f| panic!("{f:?}"));
    assert!(first.task_dataset_present(Instant::now() + LONG).unwrap());
    assert!(second.task_dataset_present(Instant::now() + LONG).unwrap());
}

fn a_run_waits_for_an_initialization_in_progress_and_then_succeeds(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_run_waits_for_an_initialization_in_progress_and_then_succeeds");
    private_dir(&root);
    let shared = parts(env);
    let points = Arc::new(Points::default());
    let (held_tx, held_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    thread::scope(|scope| {
        let a = scope.spawn(|| {
            // A is held under both exclusive leases until the test lets it go.
            let hook: Rc<seams::OpenHook> = Rc::new(move |point| {
                if point == OpenPoint::UnderInitLease {
                    held_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                }
            });
            open_here(&shared, &root, LONG, hook)
        });
        held_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        let b = scope.spawn(|| open_here(&shared, &root, LONG, counting(points.clone())));
        // B keeps classifying and retrying; it neither refuses nor finishes.
        at_least(&points.classify, 5);
        assert!(!b.is_finished(), "B waits while A holds the leases");
        assert_eq!(
            points.under_lease.load(Ordering::SeqCst),
            0,
            "B never held them"
        );
        go_tx.send(()).unwrap();
        assert!(a.join().unwrap().unwrap(), "A initialized");
        assert!(b.join().unwrap().unwrap(), "B opened the store A made");
    });
}

fn two_simultaneous_runs_on_an_empty_root_both_open_a_store(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("two_simultaneous_runs_on_an_empty_root_both_open_a_store");
    private_dir(&root);
    let go = Arc::new(std::sync::Barrier::new(2));
    let shared = parts(env);
    thread::scope(|scope| {
        let runs: Vec<_> = (0..2)
            .map(|_| {
                let go = go.clone();
                let (root, shared) = (&root, &shared);
                scope.spawn(move || {
                    go.wait();
                    open_here(shared, root, LONG, Rc::new(|_| {}))
                })
            })
            .collect();
        for run in runs {
            assert!(run.join().unwrap().unwrap());
        }
    });
}

fn a_root_that_is_partly_written_while_held_does_not_make_a_waiting_run_refuse(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_root_that_is_partly_written_while_held_does_not_make_a_waiting_run_refuse");
    private_dir(&root);
    let guards = hold_leases(&root);
    let shared = parts(env);
    let points = Arc::new(Points::default());
    thread::scope(|scope| {
        let b = scope.spawn(|| open_here(&shared, &root, LONG, counting(points.clone())));
        // B has seen the root busy.
        at_least(&points.classify, 3);
        // A is writing its files: a half-written identity and a database that is not one.
        fs::write(root.join("store.identity"), b"harflow-storage-2\n9").unwrap();
        fs::write(root.join("store.sqlite3"), b"SQLite").unwrap();
        let seen = points.classify.load(Ordering::SeqCst);
        at_least(&points.classify, seen + 8);
        assert!(
            !b.is_finished(),
            "B keeps waiting instead of refusing the partial root"
        );
        // A gives up and clears its files; B then initializes the root itself.
        fs::remove_file(root.join("store.identity")).unwrap();
        fs::remove_file(root.join("store.sqlite3")).unwrap();
        drop(guards);
        assert!(b.join().unwrap().unwrap());
    });
}

fn after_a_busy_a_root_that_names_another_store_is_refused_at_once_with_its_reason(env: &Env) {
    let schema = hf_storage::SCHEMA_VERSION;
    for (name, identity, reason) in [
        (
            "newer",
            format!(
                "harflow-storage-2\n{}\n0123456789abcdef0123456789abcdef\n",
                schema + 1
            ),
            InspectReason::NewerStore,
        ),
        (
            "older",
            format!(
                "harflow-storage-2\n{}\n0123456789abcdef0123456789abcdef\n",
                schema - 1
            ),
            InspectReason::UnsupportedLayout,
        ),
    ] {
        let root = env.ctx.dir.join(format!("final-{name}"));
        private_dir(&root);
        let guards = hold_leases(&root);
        let shared = parts(env);
        let points = Arc::new(Points::default());
        thread::scope(|scope| {
            let b = scope.spawn(|| open_here(&shared, &root, LONG, counting(points.clone())));
            at_least(&points.classify, 3);
            fs::write(root.join("store.identity"), identity.as_bytes()).unwrap();
            // The leases are still held: the reason comes from the parsed identity, not
            // from the expiry of the wait.
            let started = Instant::now();
            let failure = b.join().unwrap().expect_err("a refusal");
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{name}: promptly"
            );
            match failure {
                RunFailure::State(inspection) => assert_eq!(inspection.reason, reason, "{name}"),
                other => panic!("{name}: {other:?}"),
            }
        });
        drop(guards);
    }
}

fn a_root_held_past_the_cutoff_is_busy_and_nothing_is_created(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_root_held_past_the_cutoff_is_busy_and_nothing_is_created");
    private_dir(&root);
    let guards = hold_leases(&root);
    let started = Instant::now();
    let failure = refusal(open(env, &root, Duration::from_millis(400)));
    assert!(
        started.elapsed() >= Duration::from_millis(350),
        "it waited for the cutoff"
    );
    assert!(
        matches!(&failure, RunFailure::Busy(text) if text.contains("No launch intent was recorded")),
        "state_busy before T0, never an unknown outcome: {failure:?}"
    );
    drop(guards);
    let names: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().all(|n| n == "store.lock" || n == "io.lock"),
        "only the lock files the holder made: {names:?}"
    );
}

fn a_root_released_just_before_the_cutoff_is_opened(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_root_released_just_before_the_cutoff_is_opened");
    private_dir(&root);
    let guards = hold_leases(&root);
    let shared = parts(env);
    let points = Arc::new(Points::default());
    thread::scope(|scope| {
        let b = scope.spawn(|| {
            open_here(
                &shared,
                &root,
                Duration::from_secs(20),
                counting(points.clone()),
            )
        });
        at_least(&points.classify, 5);
        drop(guards);
        assert!(b.join().unwrap().unwrap());
    });
}

fn an_exhausted_cutoff_is_busy_before_anything_is_classified(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("an_exhausted_cutoff_is_busy_before_anything_is_classified");
    private_dir(&root);
    let state = state_root(&root);
    let now = Instant::now();
    let result = open_checked(&Open {
        root: &state,
        admitted: &env.admitted,
        deadline: now + LAUNCH_RESERVE,
        cutoff: now,
    });
    assert!(matches!(result, Err(RunFailure::Busy(_))));
    assert!(fs::read_dir(&root).unwrap().next().is_none(), "untouched");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn open_race_cases() {
    super::cancel_subprocess::require_case("task_runtime::tests::open_race::open_race_cases");
    let _serial = serial_case();
    require_clean_environment();
    // One admission serves every case: hashing the test binary takes seconds.
    let env = env("open-race");
    a_run_opens_a_store_that_another_run_holds_open(&env);
    a_run_waits_for_an_initialization_in_progress_and_then_succeeds(&env);
    two_simultaneous_runs_on_an_empty_root_both_open_a_store(&env);
    a_root_that_is_partly_written_while_held_does_not_make_a_waiting_run_refuse(&env);
    after_a_busy_a_root_that_names_another_store_is_refused_at_once_with_its_reason(&env);
    a_root_held_past_the_cutoff_is_busy_and_nothing_is_created(&env);
    a_root_released_just_before_the_cutoff_is_opened(&env);
    an_exhausted_cutoff_is_busy_before_anything_is_classified(&env);
    super::open_wait::rowless_cases(&env);
}
