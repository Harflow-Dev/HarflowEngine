#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A whole `run` (admission, open stage, T0) on an empty, an own-lock-only and a refused
//! root: the first two reach T0 and the launch, the last stops before anything is recorded.
use super::{
    harness::{Ctx, deadline, dispatcher_hooks, open_reader, request, require_clean_environment},
    open_stage::state_root,
    serial_case,
};
use crate::task_runtime::{Error, run_for_ctl_exit, seams};
use hf_application::ctl::task_run::RunFailure;
use hf_domain::ctl::inspect::InspectReason;
use std::{
    cell::Cell,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    rc::Rc,
};

/// A hook at T0 that counts arrivals and fails them, so no owner is started.
fn t0_counter() -> (Rc<Cell<usize>>, Rc<seams::DispatchHook>) {
    let count = Rc::new(Cell::new(0));
    let seen = count.clone();
    let hook = Rc::new(move |point: seams::DispatchPoint, _: &_| {
        if point != seams::DispatchPoint::AfterT0 {
            return Ok(());
        }
        seen.set(seen.get() + 1);
        Err(Error::Io(std::io::Error::other("injected failure")))
    });
    (count, hook)
}
fn private_dir(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn candidates(ctx: &Ctx) -> usize {
    open_reader(&ctx.root())
        .runtime_mutation_candidates(
            &hf_interfaces::task_runtime::CanonicalLaunchValidator,
            64,
            deadline(),
        )
        .unwrap()
        .len()
}
fn names(root: &Path) -> Vec<String> {
    let mut found: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    found
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_on_an_empty_or_own_lock_only_root_reaches_the_launch() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::empty_root_run::run_on_an_empty_or_own_lock_only_root_reaches_the_launch",
    );
    let _serial = serial_case();
    require_clean_environment();
    for (name, locks) in [("run-empty", false), ("run-locks", true)] {
        let ctx = Ctx::new(name);
        let (count, hook) = t0_counter();
        let _hooks = dispatcher_hooks(&ctx, Some(hook));
        let root = ctx.root();
        private_dir(&root);
        if locks {
            for lock in ["store.lock", "io.lock"] {
                fs::write(root.join(lock), b"").unwrap();
                fs::set_permissions(root.join(lock), fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        let inode = fs::metadata(&root).unwrap().ino();
        let result = run_for_ctl_exit(&state_root(&root), &request(&ctx));
        // The injected failure at T0 is the unknown outcome of a launch that was attempted.
        assert!(
            matches!(result, Err(RunFailure::Unknown(_))),
            "{name}: {result:?}"
        );
        assert_eq!(count.get(), 1, "{name}: T0 was reached once");
        assert_eq!(candidates(&ctx), 1, "{name}: one launch intent");
        assert_eq!(
            fs::metadata(&root).unwrap().ino(),
            inode,
            "{name}: same root"
        );
        assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700, "{name}");
        assert_eq!(
            ctx.fake.starts(),
            0,
            "{name}: the injected failure stops the launch"
        );
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_on_a_stray_root_is_refused_before_any_t0_probe_or_spawn() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::empty_root_run::run_on_a_stray_root_is_refused_before_any_t0_probe_or_spawn",
    );
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("run-stray");
    let (count, hook) = t0_counter();
    let _hooks = dispatcher_hooks(&ctx, Some(hook));
    let root = ctx.root();
    private_dir(&root);
    fs::write(root.join("stray.txt"), b"mine").unwrap();
    let inode = fs::metadata(root.join("stray.txt")).unwrap().ino();
    let failure = run_for_ctl_exit(&state_root(&root), &request(&ctx)).unwrap_err();
    match failure {
        RunFailure::State(inspection) => {
            assert_eq!(inspection.reason, InspectReason::UnmarkedNonempty);
            assert_eq!(inspection.state_root, root.to_str().unwrap());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(count.get(), 0, "no T0");
    assert_eq!(ctx.fake.starts(), 0, "no probe or spawn");
    assert_eq!(names(&root), ["stray.txt"], "no lock file, no store file");
    assert_eq!(fs::read(root.join("stray.txt")).unwrap(), b"mine");
    assert_eq!(fs::metadata(root.join("stray.txt")).unwrap().ino(), inode);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_that_reaches_the_cutoff_before_t0_is_state_busy_and_records_nothing() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::empty_root_run::run_that_reaches_the_cutoff_before_t0_is_state_busy_and_records_nothing",
    );
    use crate::task_runtime::dispatch_failure::LAUNCH_RESERVE;
    use std::time::{Duration, Instant};
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("run-cutoff");
    let budget = Duration::from_secs(25);
    let started = Rc::new(Cell::new(None::<Instant>));
    let reached = Rc::new(Cell::new(0));
    let (t0, _) = t0_counter();
    let hook = {
        let (started, reached, t0) = (started.clone(), reached.clone(), t0.clone());
        Rc::new(move |point: seams::DispatchPoint, _: &_| {
            match point {
                seams::DispatchPoint::BeforeIntentRootCheck => {
                    reached.set(reached.get() + 1);
                    // The launch reserve begins while the run still holds the open store.
                    let until = started.get().unwrap() + budget - LAUNCH_RESERVE
                        + Duration::from_millis(100);
                    std::thread::sleep(until.saturating_duration_since(Instant::now()));
                }
                seams::DispatchPoint::AfterT0 => t0.set(t0.get() + 1),
            }
            Ok(())
        })
    };
    let _hooks = dispatcher_hooks(&ctx, Some(hook));
    let clock = started.clone();
    let _budget = seams::install_budget(Rc::new(move || {
        clock.set(Some(Instant::now()));
        Some(budget)
    }));
    let root = ctx.root();
    let failure = run_for_ctl_exit(&state_root(&root), &request(&ctx)).unwrap_err();
    assert!(
        matches!(&failure, RunFailure::Busy(text) if text.contains("No launch intent was recorded")),
        "state_busy, never an unknown outcome: {failure:?}"
    );
    assert_eq!(reached.get(), 1, "the run got as far as the pre-T0 checks");
    assert_eq!(t0.get(), 0, "no T0");
    assert_eq!(candidates(&ctx), 0, "no launch intent");
    assert_eq!(ctx.fake.starts(), 0, "no probe or spawn");
}
