#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The NotStarted branch under the shared startup budget: a refusal under a slow writer that
//! finishes inside the budget is still the definite refusal, and a writer that does not settle
//! inside it turns the refusal into retention.
use super::{
    ack_loss::is_unknown,
    cancel_subprocess::require_case,
    harness::{Ctx, Outcome, Script, WriterConfig, drive_case},
    serial_case,
    startup_rig::{Delays, OwnerRig, Reply, reply_kind, secs},
};
use crate::task_runtime::{Error, dispatch::classify, io};
use std::{rc::Rc, time::Instant};

const STEPS: &str = "read,init,text,result,exit:0";

fn delayed(seconds: f64) -> WriterConfig {
    WriterConfig {
        exchange_delay: Some(secs(seconds)),
        ..WriterConfig::default()
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_refusal_under_a_slow_writer_inside_the_budget_is_a_definite_not_started() {
    require_case(
        "task_runtime::tests::startup_refusal::a_refusal_under_a_slow_writer_inside_the_budget_is_a_definite_not_started",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sr-slow");
    let seed = ctx.seed(STEPS, "2.0.0");
    let script = Rc::new(Script::default());
    let began = Instant::now();
    let mut rig = OwnerRig::start(
        &ctx,
        &seed,
        &delayed(6.0),
        &script,
        Delays::default(),
        io::startup_deadline(),
    )
    .unwrap();
    let outcome = drive_case(&mut rig.runtime);
    let elapsed = began.elapsed();
    let reply = rig.finish(&ctx);
    // The writer answered 6 s late, past a 5 s window and inside the 30 s budget.
    assert!(elapsed >= secs(6.0) && elapsed < io::STARTUP, "{elapsed:?}");
    assert_eq!(outcome, Outcome::Settled(0));
    assert_eq!(reply_kind(reply), Reply::NotStarted);
    assert_eq!(ctx.fake.starts(), 0);
    assert_eq!(seed.task_status(), None);
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_not_started_commit_past_the_startup_deadline_is_not_a_definite_refusal() {
    require_case(
        "task_runtime::tests::startup_refusal::a_not_started_commit_past_the_startup_deadline_is_not_a_definite_refusal",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sr-late");
    let seed = ctx.seed(STEPS, "2.0.0");
    let script = Rc::new(Script::default());
    let began = Instant::now();
    let mut rig = OwnerRig::start(
        &ctx,
        &seed,
        &delayed(5.0),
        &script,
        Delays::default(),
        began + secs(3.5),
    )
    .unwrap();
    let error = rig.runtime.initialize().expect_err("start fails");
    let elapsed = began.elapsed();
    // The reply wait ends at the shared deadline: retention, reported as unknown.
    assert!(matches!(error, Error::Poisoned), "{error:?}");
    assert!(elapsed >= secs(3.4) && elapsed < secs(5.5), "{elapsed:?}");
    assert!(is_unknown(&classify(error)));
    assert_eq!(ctx.fake.starts(), 0);
    assert_eq!(reply_kind(rig.finish(&ctx)), Reply::Nothing);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_writer_that_settles_inside_the_budget_keeps_the_refusal_definite() {
    require_case(
        "task_runtime::tests::startup_refusal::a_writer_that_settles_inside_the_budget_keeps_the_refusal_definite",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sr-settle-ok");
    let seed = ctx.seed(STEPS, "2.0.0");
    let script = Rc::new(Script::default());
    let delays = Delays {
        writer_exit: secs(1.0),
        ..Delays::default()
    };
    let startup = Instant::now() + secs(8.0);
    let mut rig = OwnerRig::start(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &script,
        delays,
        startup,
    )
    .unwrap();
    let error = rig.runtime.initialize().expect_err("a refusal is an error");
    assert!(matches!(error, Error::NotStarted(ref reason) if reason == "unsupported_version"));
    assert_eq!(reply_kind(rig.finish(&ctx)), Reply::NotStarted);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_writer_that_does_not_settle_by_the_deadline_turns_the_refusal_into_retention() {
    require_case(
        "task_runtime::tests::startup_refusal::a_writer_that_does_not_settle_by_the_deadline_turns_the_refusal_into_retention",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sr-settle-late");
    let seed = ctx.seed(STEPS, "2.0.0");
    let script = Rc::new(Script::default());
    // The writer answers at once and then lingers 5 s before it exits.
    let delays = Delays {
        writer_exit: secs(5.0),
        ..Delays::default()
    };
    let began = Instant::now();
    let startup = began + secs(3.0);
    let mut rig = OwnerRig::start(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &script,
        delays,
        startup,
    )
    .unwrap();
    let error = rig.runtime.initialize().expect_err("start fails");
    let elapsed = began.elapsed();
    assert!(matches!(error, Error::Poisoned), "{error:?}");
    assert!(elapsed >= secs(2.9) && elapsed < secs(5.0), "{elapsed:?}");
    assert!(is_unknown(&classify(error)));
    // The reply was withheld: the dispatcher never saw the definite refusal.
    assert_eq!(reply_kind(rig.finish(&ctx)), Reply::Nothing);
    assert_eq!(ctx.fake.starts(), 0);
}
