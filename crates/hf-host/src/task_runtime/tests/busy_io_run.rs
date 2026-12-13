#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A whole `run` whose `io.lock` is taken by another holder at the last check before T0
//! (`BeforeIntentRootCheck`): the T0 open and commit wait for the lock only until the run's
//! cutoff (the command deadline less `LAUNCH_RESERVE`), never past it.
//!
//! * released shortly after: the run reaches T0 (the injected failure after T0 stands for the
//!   launch, as in `empty_root_run`);
//! * held past the cutoff, and released after it but before `deadline - 1 s`: `state_busy`,
//!   and no launch intent, so the poll did not outlive the cutoff (a late T0 would record one);
//!
//! The refusal of the held-past-cutoff case carries the text of a `Busy` from the T0
//! preparation (a poll that reached the cutoff), not the text of the cutoff check before it.
use super::{
    harness::{Ctx, dispatcher_hooks, open_reader, request, require_clean_environment},
    open_stage::state_root,
    serial_case,
};
use crate::task_runtime::{
    Error,
    dispatch_failure::{self, LAUNCH_RESERVE},
    run_for_ctl_exit, seams,
};
use hf_application::{ctl::task_run::RunFailure, lease::LeaseMode};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// A command deadline that leaves room for the admission before the cutoff.
/// The admission (hashing the test binary) takes about 12 s of it before the cutoff, which is
/// the same budget `empty_root_run` uses.
const BUDGET: Duration = Duration::from_secs(25);
/// How long after the cutoff the lock is released: before `deadline - 1 s`.
const PAST_CUTOFF: Duration = Duration::from_secs(3);

/// When the holder lets go of `io.lock`.
#[derive(Clone, Copy)]
enum Release {
    /// This long after taking it.
    Brief(Duration),
    /// This long after the run's start.
    AtRunOffset(Duration),
}

/// What the hooks observed.
struct Seen {
    started: Cell<Option<Instant>>,
    reached: Cell<usize>,
    taken: Cell<Option<Instant>>,
    until: Cell<Option<Instant>>,
    t0: Cell<usize>,
    holder: RefCell<Option<JoinHandle<()>>>,
}
impl Seen {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            started: Cell::new(None),
            reached: Cell::new(0),
            taken: Cell::new(None),
            until: Cell::new(None),
            t0: Cell::new(0),
            holder: RefCell::new(None),
        })
    }
    /// Lets go of the lock (waiting for the releasing thread), so the root can be read.
    fn release(&self) {
        if let Some(holder) = self.holder.borrow_mut().take() {
            holder.join().unwrap();
        }
    }
}

/// Takes `io.lock` at the last pre-T0 check, and fails every run that reaches T0.
fn hook(seen: &Rc<Seen>, io_lock: std::path::PathBuf, release: Release) -> Rc<seams::DispatchHook> {
    let seen = seen.clone();
    Rc::new(move |point: seams::DispatchPoint, _: &_| {
        match point {
            seams::DispatchPoint::BeforeIntentRootCheck => {
                seen.reached.set(seen.reached.get() + 1);
                let now = Instant::now();
                seen.taken.set(Some(now));
                let guard = hf_platform::lease::shared()
                    .acquire(
                        &io_lock,
                        LeaseMode::Exclusive,
                        false,
                        now + Duration::from_secs(5),
                    )
                    .unwrap();
                let until = match release {
                    Release::Brief(after) => now + after,
                    Release::AtRunOffset(after) => seen.started.get().unwrap() + after,
                };
                seen.until.set(Some(until));
                let holder = thread::spawn(move || {
                    thread::sleep(until.saturating_duration_since(Instant::now()));
                    drop(guard);
                });
                *seen.holder.borrow_mut() = Some(holder);
            }
            seams::DispatchPoint::AfterT0 => {
                seen.t0.set(seen.t0.get() + 1);
                return Err(Error::Io(std::io::Error::other("injected failure")));
            }
        }
        Ok(())
    })
}

struct Outcome {
    result: Result<String, RunFailure>,
    seen: Rc<Seen>,
    ctx: Ctx,
    ended: Instant,
}

/// One whole run with the lock taken at the last pre-T0 check; the lock is released and the
/// holder joined before this returns, so the root can be read.
fn run_holding(name: &str, budget: Option<Duration>, release: Release) -> Outcome {
    require_clean_environment();
    let ctx = Ctx::new(name);
    let seen = Seen::new();
    let _hooks = dispatcher_hooks(&ctx, Some(hook(&seen, ctx.root().join("io.lock"), release)));
    // Installed after `dispatcher_hooks`, whose 120 s budget it replaces.
    let clock = seen.clone();
    let _budget = budget.map(|budget| {
        seams::install_budget(Rc::new(move || {
            clock.started.set(Some(Instant::now()));
            Some(budget)
        }))
    });
    let result = run_for_ctl_exit(&state_root(&ctx.root()), &request(&ctx));
    let ended = Instant::now();
    seen.release();
    Outcome {
        result,
        seen,
        ctx,
        ended,
    }
}

fn candidates(ctx: &Ctx) -> usize {
    open_reader(&ctx.root())
        .runtime_mutation_candidates(
            &hf_interfaces::task_runtime::CanonicalLaunchValidator,
            64,
            Instant::now() + Duration::from_secs(20),
        )
        .unwrap()
        .len()
}

fn text_of(failure: RunFailure) -> String {
    match failure {
        RunFailure::Busy(text) => text,
        other => panic!("expected state_busy, got {other:?}"),
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_run_whose_io_lock_is_held_briefly_before_t0_waits_and_starts_its_task() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::busy_io_run::a_run_whose_io_lock_is_held_briefly_before_t0_waits_and_starts_its_task",
    );
    let _serial = serial_case();
    let outcome = run_holding("io-brief", None, Release::Brief(Duration::from_secs(1)));
    // The injected failure after T0 is the unknown outcome of a launch that was attempted.
    assert!(
        matches!(outcome.result, Err(RunFailure::Unknown(_))),
        "{:?}",
        outcome.result
    );
    assert_eq!(outcome.seen.reached.get(), 1);
    assert_eq!(outcome.seen.t0.get(), 1, "T0 was reached once");
    assert!(
        outcome.ended >= outcome.seen.until.get().unwrap(),
        "the run did not wait for the lock"
    );
    assert_eq!(candidates(&outcome.ctx), 1, "one launch intent");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_run_whose_io_lock_outlasts_the_cutoff_is_state_busy_and_never_records_a_late_t0() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::busy_io_run::a_run_whose_io_lock_outlasts_the_cutoff_is_state_busy_and_never_records_a_late_t0",
    );
    let _serial = serial_case();
    // Held from before the cutoff until 3 s after it, so before `deadline - 1 s`: a poll that
    // outlived the cutoff would get the lock and record T0 inside the launch reserve.
    let outcome = run_holding(
        "io-reserve",
        Some(BUDGET),
        Release::AtRunOffset(BUDGET - LAUNCH_RESERVE + PAST_CUTOFF),
    );
    let seen = &outcome.seen;
    let start = seen.started.get().unwrap();
    let cutoff = start + BUDGET - LAUNCH_RESERVE;
    assert_eq!(
        seen.reached.get(),
        1,
        "the run got as far as the pre-T0 checks"
    );
    assert!(
        seen.taken.get().unwrap() < cutoff,
        "the lock was taken before the cutoff"
    );
    let until = seen.until.get().unwrap();
    assert!(
        until + Duration::from_secs(1) < start + BUDGET,
        "released before deadline - 1 s"
    );
    let failure = outcome.result.unwrap_err();
    assert!(
        outcome.ended < until,
        "the run waited for the lock past its cutoff"
    );
    // A `Busy` from the T0 preparation is the definite `state_busy`; the cutoff check before it
    // would have answered with the deadline text.
    let text = text_of(failure);
    assert_eq!(text, text_of(dispatch_failure::busy()));
    assert_ne!(text, text_of(dispatch_failure::out_of_time()));
    assert_eq!(seen.t0.get(), 0, "no T0");
    assert_eq!(candidates(&outcome.ctx), 0, "no launch intent");
    assert_eq!(outcome.ctx.fake.starts(), 0, "no probe or spawn");
}
