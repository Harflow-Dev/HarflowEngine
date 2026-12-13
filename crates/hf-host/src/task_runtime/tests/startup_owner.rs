#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The owner's shared startup budget: delays at every startup stage add up against one
//! deadline, and the first stage that runs past it fails the start.
use super::{
    ack_loss::is_unknown,
    cancel_subprocess::require_case,
    harness::{Act, Ctx, Outcome, Script, Seed, WriterConfig, drive_case},
    serial_case,
    startup_rig::{Delays, OwnerRig, Reply, reply_kind, secs},
};
use crate::task_runtime::{Error, dispatch::classify, io, seams::OwnerPoint};
use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;
const STEPS: &str = "read,init,text,result,exit:0";

fn seeded(name: &str) -> (Ctx, Seed) {
    let ctx = Ctx::new(name);
    let seed = ctx.seed(STEPS, VERSION);
    (ctx, seed)
}
fn pause(seconds: f64) -> Act {
    Act::Pause(Box::new(move |_| std::thread::sleep(secs(seconds))))
}
/// A writer hook that sleeps once, at the first acknowledgement it sends.
fn slow_first_ack(seconds: f64) -> WriterConfig {
    let sent = Arc::new(AtomicUsize::new(0));
    WriterConfig {
        writer: Some(Arc::new(move |point, _| {
            if point == crate::task_runtime::seams::WriterPoint::BeforeAckSend
                && sent.fetch_add(1, Ordering::AcqRel) == 0
            {
                std::thread::sleep(secs(seconds));
            }
            false
        })),
        ..WriterConfig::default()
    }
}
struct Failed {
    error: Error,
    elapsed: Duration,
    rig: OwnerRig,
}
/// Runs the owner's start phase with a shrunken shared deadline until it fails.
fn fail_start(
    (ctx, seed): &(Ctx, Seed),
    config: &WriterConfig,
    script: &Rc<Script>,
    delays: Delays,
    startup: f64,
) -> Failed {
    let began = Instant::now();
    let mut rig = OwnerRig::start(ctx, seed, config, script, delays, began + secs(startup))
        .expect("owner entry");
    let error = rig.runtime.initialize().expect_err("the start must fail");
    Failed {
        error,
        elapsed: began.elapsed(),
        rig,
    }
}
fn assert_between(elapsed: Duration, low: f64, high: f64) {
    assert!(
        elapsed >= secs(low) && elapsed < secs(high),
        "elapsed {elapsed:?} outside [{low}, {high})"
    );
}
fn assert_unknown_after(failed: &Failed) {
    assert!(
        matches!(failed.error, Error::Poisoned),
        "{:?}",
        failed.error
    );
    assert!(is_unknown(&classify(Error::Poisoned)));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn delays_at_every_stage_add_up_against_one_production_budget() {
    require_case(
        "task_runtime::tests::startup_owner::delays_at_every_stage_add_up_against_one_production_budget",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("su-success");
    let script = Rc::new(Script::default()).on(OwnerPoint::AfterT1, pause(2.0));
    let delays = Delays {
        invitation: secs(1.5),
        environment: secs(3.0),
        writer_ready: secs(6.5),
        ..Delays::default()
    };
    let began = Instant::now();
    let config = WriterConfig::default();
    let startup = io::startup_deadline();
    let mut rig = OwnerRig::start(&ctx, &seed, &config, &script, delays, startup).unwrap();
    let outcome = drive_case(&mut rig.runtime);
    let elapsed = began.elapsed();
    let reply = rig.finish(&ctx);
    assert_eq!(outcome, Outcome::Settled(0));
    assert_eq!(reply_kind(reply), Reply::Started);
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
    // 1.5 + 3 + 6.5 + 2 seconds of delay: more than any single 5 s window and one stage
    // (the writer's ready frame) alone longer than it, yet inside the 30 s budget.
    assert!(
        elapsed >= secs(12.9) && elapsed < io::STARTUP,
        "{elapsed:?}"
    );
    assert_eq!(ctx.fake.starts(), 1);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn owner_entry_fails_when_the_invitation_outlasts_the_startup_budget() {
    require_case(
        "task_runtime::tests::startup_owner::owner_entry_fails_when_the_invitation_outlasts_the_startup_budget",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("su-entry");
    let script = Rc::new(Script::default());
    let delays = Delays {
        invitation: secs(3.0),
        ..Delays::default()
    };
    let began = Instant::now();
    let result = OwnerRig::start(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &script,
        delays,
        began + secs(1.5),
    );
    // run_owner returns 1 for any entry error: the dispatcher sees end of file, never a reply.
    assert!(matches!(result, Err(Error::Poisoned)));
    // The rig returns only after its 3 s invitation delay has run out, so the upper bound
    // sits above that delay: what is pinned is the failure (and no state), not a fast return.
    assert_between(began.elapsed(), 1.4, 4.5);
    assert_eq!(seed.task_status(), None);
    assert_eq!(ctx.fake.starts(), 0);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_owner_returns_one_when_its_entry_fails() {
    require_case("task_runtime::tests::startup_owner::run_owner_returns_one_when_its_entry_fails");
    let _serial = serial_case();
    let (_ctx, seed) = seeded("su-run-owner");
    // No inherited private descriptors exist in a test process, so entry is refused.
    assert_eq!(crate::task_runtime::run_owner(seed.root.clone()), 1);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn environment_reception_fails_at_the_startup_deadline() {
    require_case(
        "task_runtime::tests::startup_owner::environment_reception_fails_at_the_startup_deadline",
    );
    let _serial = serial_case();
    let delays = Delays {
        environment: secs(4.5),
        ..Delays::default()
    };
    let case = seeded("su-environment");
    let script = Rc::new(Script::default());
    let failed = fail_start(&case, &WriterConfig::default(), &script, delays, 2.5);
    assert_unknown_after(&failed);
    assert_between(failed.elapsed, 2.4, 4.4);
    // The intent arrived before the environment; the writer was never started.
    assert!(failed.rig.runtime.writer.is_none() && failed.rig.runtime.intent.is_some());
    assert_eq!(case.1.task_status(), None);
    failed.rig.finish(&case.0);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_ready_wait_fails_at_the_startup_deadline_not_a_fresh_window() {
    require_case(
        "task_runtime::tests::startup_owner::the_ready_wait_fails_at_the_startup_deadline_not_a_fresh_window",
    );
    let _serial = serial_case();
    let delays = Delays {
        writer_ready: secs(4.5),
        ..Delays::default()
    };
    let case = seeded("su-ready");
    let script = Rc::new(Script::default());
    let failed = fail_start(&case, &WriterConfig::default(), &script, delays, 2.5);
    assert_unknown_after(&failed);
    assert_between(failed.elapsed, 2.4, 4.4);
    let runtime = &failed.rig.runtime;
    assert!(runtime.writer.is_some() && runtime.envelope.is_none());
    assert_eq!(case.1.task_status(), None);
    failed.rig.finish(&case.0);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_intent_acknowledgement_fails_at_the_startup_deadline() {
    require_case(
        "task_runtime::tests::startup_owner::the_intent_acknowledgement_fails_at_the_startup_deadline",
    );
    let _serial = serial_case();
    let case = seeded("su-intent-ack");
    let script = Rc::new(Script::default());
    let failed = fail_start(&case, &slow_first_ack(4.0), &script, Delays::default(), 2.5);
    assert_unknown_after(&failed);
    assert_between(failed.elapsed, 2.4, 4.0);
    assert!(failed.rig.runtime.envelope.is_some());
    assert_eq!(ctx_starts(&case), 0);
    failed.rig.finish(&case.0);
}

fn ctx_starts(case: &(Ctx, Seed)) -> usize {
    case.0.fake.starts()
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn prepare_claude_fails_when_the_budget_ran_out_before_it() {
    require_case(
        "task_runtime::tests::startup_owner::prepare_claude_fails_when_the_budget_ran_out_before_it",
    );
    let _serial = serial_case();
    let case = seeded("su-prepare");
    let script = Rc::new(Script::default()).on(OwnerPoint::AfterT1, pause(3.0));
    let Failed {
        error,
        elapsed,
        rig,
    } = fail_start(
        &case,
        &WriterConfig::default(),
        &script,
        Delays::default(),
        2.0,
    );
    assert!(!matches!(error, Error::NotStarted(_)), "{error:?}");
    assert!(is_unknown(&classify(error)));
    assert_between(elapsed, 2.9, 5.0);
    assert_eq!(ctx_starts(&case), 0, "no agent was started");
    assert_eq!(case.1.task_status(), None);
    rig.finish(&case.0);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_spawn_acknowledgement_fails_at_the_startup_deadline() {
    require_case(
        "task_runtime::tests::startup_owner::the_spawn_acknowledgement_fails_at_the_startup_deadline",
    );
    let _serial = serial_case();
    let case = seeded("su-spawn-ack");
    let config = WriterConfig {
        exchange_delay: Some(secs(5.0)),
        ..WriterConfig::default()
    };
    let script = Rc::new(Script::default());
    let failed = fail_start(&case, &config, &script, Delays::default(), 4.0);
    assert_unknown_after(&failed);
    assert_between(failed.elapsed, 3.9, 5.5);
    assert!(failed.rig.runtime.agent.is_some(), "the agent was spawned");
    failed.rig.finish(&case.0);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn initial_input_fails_when_the_budget_ran_out_after_publication() {
    require_case(
        "task_runtime::tests::startup_owner::initial_input_fails_when_the_budget_ran_out_after_publication",
    );
    let _serial = serial_case();
    let case = seeded("su-input");
    let script = Rc::new(Script::default()).on(OwnerPoint::AfterT2, pause(4.0));
    let failed = fail_start(
        &case,
        &WriterConfig::default(),
        &script,
        Delays::default(),
        3.0,
    );
    assert!(
        matches!(failed.error, Error::Poisoned),
        "{:?}",
        failed.error
    );
    assert_between(failed.elapsed, 3.9, 6.0);
    // T2 was acknowledged before the budget ran out: the task is visible and running, the
    // retained path follows, and no Started reply was sent.
    assert_eq!(case.1.task_status().as_deref(), Some("running"));
    assert!(failed.rig.runtime.agent.is_some());
    let reply = failed.rig.finish(&case.0);
    assert_eq!(reply_kind(reply), Reply::Nothing);
}
