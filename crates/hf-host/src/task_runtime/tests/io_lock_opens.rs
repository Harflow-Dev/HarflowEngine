#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The opens and the T0 commit of the task runtime under a busy `io.lock`: each waits for the
//! lock before any effect until its own cutoff, and a `Busy` or an expired deadline from the
//! T0 preparation records nothing.
//!
//! * `prepare` (T0): `Busy` at the caller's cutoff and `DeadlineExceeded` leave no
//!   `ownership_records` row and the same T0 still succeeds afterwards; both map to `state_busy`;
//! * the owner's validation open and the task writer's open succeed when the lock is held
//!   only briefly, and the validation open is `Busy` when it outlasts its cutoff.
use super::{
    harness::{Ctx, deadline},
    serial_case,
};
use crate::task_runtime::{
    Error, HeldRoot,
    dispatch_failure::{self, busy_before_t0},
    prepare,
};
use hf_application::{
    ctl::task_run::RunFailure,
    lease::{LeaseGuard, LeaseMode},
};
use std::{
    path::Path,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;
const PROMPT: &str = "Run the scripted task.";

fn hold_io(root: &Path) -> Box<dyn LeaseGuard> {
    hf_platform::lease::shared()
        .acquire(
            &root.join("io.lock"),
            LeaseMode::Exclusive,
            false,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap()
}
/// Drops `guard` after `delay` on another thread.
fn release_after(guard: Box<dyn LeaseGuard>, delay: Duration) -> JoinHandle<()> {
    thread::spawn(move || {
        thread::sleep(delay);
        drop(guard);
    })
}
fn text_of(failure: RunFailure) -> String {
    match failure {
        RunFailure::Busy(text) => text,
        other => panic!("expected state_busy, got {other:?}"),
    }
}
fn recorded(seed: &super::probe::Seed) -> bool {
    seed.store()
        .read_lifecycle(&seed.binding, deadline())
        .unwrap()
        .is_some()
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn t0_waits_for_a_busy_io_lock_only_until_its_cutoff_and_records_nothing_before_it_succeeds() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::io_lock_opens::t0_waits_for_a_busy_io_lock_only_until_its_cutoff_and_records_nothing_before_it_succeeds",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("io-lock-t0");
    let seed = ctx.seed_unprepared("read", VERSION, PROMPT);
    let hold = HeldRoot::open(&seed.root, &seed.invitation, deadline()).unwrap();
    let t0 =
        |at: Instant, cutoff: Instant| prepare(&hold, &seed.preparation, &seed.intent, at, cutoff);

    // Busy: the deadline is far, the cutoff is now, so the poll stops at the cutoff.
    let guard = hold_io(&seed.root);
    let now = Instant::now();
    let result = t0(now + Duration::from_secs(20), now);
    assert!(
        matches!(result, Err(Error::Storage(hf_storage::Error::Busy))),
        "{result:?}"
    );
    assert!(
        now.elapsed() < Duration::from_secs(10),
        "bounded by the cutoff"
    );
    drop(guard);
    assert!(!recorded(&seed), "no ownership record after a Busy T0");

    // An expired deadline is a storage deadline error before anything is written.
    let past = Instant::now();
    let result = t0(past, past);
    assert!(
        matches!(
            result,
            Err(Error::Storage(hf_storage::Error::DeadlineExceeded))
        ),
        "{result:?}"
    );
    assert!(!recorded(&seed), "no ownership record after an expired T0");

    // Nothing was consumed: a lock held only briefly is waited out within the cutoff.
    let holder = release_after(hold_io(&seed.root), Duration::from_millis(500));
    t0(deadline(), deadline()).unwrap();
    holder.join().unwrap();
    assert!(recorded(&seed));
}

#[test]
fn a_busy_or_expired_t0_maps_to_state_busy_with_its_own_text() {
    let busy = text_of(busy_before_t0(&hf_storage::Error::Busy));
    let late = text_of(busy_before_t0(&hf_storage::Error::DeadlineExceeded));
    assert_eq!(busy, text_of(dispatch_failure::busy()));
    assert_eq!(late, text_of(dispatch_failure::out_of_time()));
    for text in [busy, late] {
        assert!(text.contains("No launch intent was recorded."), "{text}");
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_owner_validation_and_task_writer_opens_wait_out_a_briefly_held_io_lock() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::io_lock_opens::the_owner_validation_and_task_writer_opens_wait_out_a_briefly_held_io_lock",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("io-lock-opens");
    let seed = ctx.seed("read", VERSION);
    let hold = HeldRoot::open(&seed.root, &seed.invitation, deadline()).unwrap();

    let holder = release_after(hold_io(&seed.root), Duration::from_millis(500));
    let store = hold.open_validation_store(Instant::now() + Duration::from_secs(20));
    holder.join().unwrap();
    assert!(store.is_ok(), "validation open: {:?}", store.err());

    let holder = release_after(hold_io(&seed.root), Duration::from_millis(500));
    let store = hold.open_writer_store(Instant::now() + Duration::from_secs(20));
    holder.join().unwrap();
    assert!(store.is_ok(), "writer open: {:?}", store.err());

    // Its cutoff is one `IO_RESERVE` before this deadline: held throughout, it is `Busy` there.
    let guard = hold_io(&seed.root);
    let started = Instant::now();
    let result = hold.open_validation_store(started + Duration::from_millis(1500));
    assert!(
        matches!(result, Err(Error::Storage(hf_storage::Error::Busy))),
        "{:?}",
        result.err()
    );
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "stopped at the cutoff"
    );
    drop(guard);
}
