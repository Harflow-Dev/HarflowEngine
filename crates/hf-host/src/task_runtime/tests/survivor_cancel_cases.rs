//! Owner survivor reporting around cancellation: each signal follows its own in-memory
//! discovery and precedes the publication, a skipped publication never delays TERM or KILL,
//! and a fatal publication keeps the owner's custody. Run in fresh processes by the
//! cancellation owner test runner.
use super::{
    harness::{Act, Ctx, Outcome, Probe, Script, WriterConfig, drive_case, start_owner, with_case},
    owner_cases::{started, wait_for},
    serial_case,
    survivor_rig::{AckMode, Rig, Step, reasons, report, strings},
};
use crate::task_runtime::seams::{self, OwnerPoint};
use hf_domain::task_lifecycle::{CancelRequest, CancelRequestOutcome};
use hf_platform::process::{OwnedSignal, SignalOutcome};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;
const TERM: &str = "task_runtime::tests::survivor_cancel_cases::discovery_precedes_term_and_the_publication_follows_it";
const KILL: &str =
    "task_runtime::tests::survivor_cancel_cases::skipped_publication_does_not_delay_term_or_kill";
const FATAL: &str = "task_runtime::tests::survivor_cancel_cases::fatal_publication_after_term_keeps_custody_and_sends_no_kill";
const ADOPT: &str = "task_runtime::tests::survivor_cancel_cases::adoption_followed_by_natural_exit_discovers_nothing";
const EXIT: &str =
    "task_runtime::tests::survivor_cancel_cases::exit_during_the_signal_stops_discovery_for_good";

fn request_once(probe: &Probe, done: &Cell<bool>, at: &str) {
    if done.replace(true) {
        return;
    }
    let request = CancelRequest {
        binding: probe.binding.clone(),
        reason: "user_requested".into(),
        requested_at: at.into(),
    };
    assert!(matches!(
        probe
            .store()
            .request_cancel(&request, super::harness::deadline()),
        Ok(CancelRequestOutcome::Requested(_))
    ));
}

/// The signal hook: records `signal:<kind>` and either lets the signal through (`real`) or
/// pretends it was sent.
fn signal_hook(rig: &Rig, real: bool, seen: Rc<RefCell<Vec<OwnedSignal>>>) -> impl Drop + use<> {
    let events = rig.events.clone();
    seams::install_cancel_signal(Rc::new(move |_, signal| {
        events.borrow_mut().push(format!("signal:{signal:?}"));
        seen.borrow_mut().push(signal);
        (!real).then_some(Ok(SignalOutcome::Sent))
    }))
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn discovery_precedes_term_and_the_publication_follows_it() {
    super::cancel_subprocess::require_case(TERM);
    let _serial = serial_case();
    let ctx = Ctx::new("sv-cancel-order");
    let seed = ctx.seed("read,gate:a,init,text,result,eofwait,exit:0", VERSION);
    let rig = Rig::new();
    rig.plan([Step::leaves(&[901_001])]);
    let _hooks = rig.install();
    let signals = Rc::default();
    let _signal = signal_hook(&rig, true, signals);
    let (probe, requested) = (seed.probe.clone(), Cell::new(false));
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                request_once(&probe, &requested, "2026-11-20T10:20:00Z");
            })),
        )
        .on(OwnerPoint::BeforeDiscover, rig.discover_act(|_| ()))
        .on(
            OwnerPoint::AfterCancelSignal,
            rig.mark_act("after-signal", |_| ()),
        );
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Settled(0));
    started(reply);
    assert_eq!(
        rig.log()[..4],
        [
            "discover",
            "signal:Terminate",
            "after-signal",
            "ack:survivor"
        ],
        "{:?}",
        rig.log()
    );
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
    let finished = report(&seed.probe, true).unwrap();
    assert!(finished["final_scan"].is_object());
    assert!(!reasons(&finished).contains(&"final_scan_not_recorded".to_owned()));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn skipped_publication_does_not_delay_term_or_kill() {
    super::cancel_subprocess::require_case(KILL);
    let _serial = serial_case();
    let ctx = Ctx::new("sv-cancel-skip-kill");
    let seed = ctx.seed(
        "read,gate:a,init,text,result,gate:b,eofwait,exit:0",
        VERSION,
    );
    let rig = Rig::new();
    rig.mode.set(AckMode::Skip);
    rig.plan([Step::leaves(&[901_002]), Step::leaves(&[901_003])]);
    let _hooks = rig.install();
    let signals = Rc::new(RefCell::new(Vec::new()));
    let _signal = signal_hook(&rig, false, signals.clone());
    let (probe, requested) = (seed.probe.clone(), Cell::new(false));
    let (callback, gates) = (signals.clone(), ctx.cleanup.clone());
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                request_once(&probe, &requested, "2026-11-20T10:21:00Z");
            })),
        )
        .on(OwnerPoint::BeforeDiscover, rig.discover_act(|_| ()))
        .on(
            OwnerPoint::AfterCancelSignal,
            Act::Pause(Box::new(move |runtime| {
                let attempts: Vec<_> = callback.borrow().clone();
                match attempts.as_slice() {
                    [OwnedSignal::Terminate] => {
                        let adopted = runtime.cancel.adopted_at_for_test().unwrap();
                        runtime
                            .control_cancel(adopted + Duration::from_millis(4_999))
                            .unwrap();
                        assert_eq!(callback.borrow().len(), 1, "no KILL before five seconds");
                        runtime
                            .control_cancel(adopted + Duration::from_secs(5))
                            .unwrap();
                    }
                    [OwnedSignal::Terminate, OwnedSignal::Kill] => {
                        gates.gates.borrow_mut().open("a");
                        gates.gates.borrow_mut().open("b");
                    }
                    other => panic!("unexpected signal sequence: {other:?}"),
                }
            })),
        );
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Settled(0));
    started(reply);
    assert_eq!(
        signals.borrow().as_slice(),
        [OwnedSignal::Terminate, OwnedSignal::Kill]
    );
    let log = rig.log();
    let position = |name: &str| log.iter().position(|e| e == name).unwrap();
    assert!(position("discover") < position("signal:Terminate"));
    assert!(position("signal:Terminate") < position("signal:Kill"));
    assert!(
        log.iter().any(|e| e == "ack:survivor-skipped"),
        "skipped publications were acknowledged and the owner went on: {log:?}"
    );
    // Every discovery is followed by its own signal before it is published.
    let kills = log.iter().filter(|e| *e == "signal:Kill").count();
    assert_eq!(kills, 1);
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
    assert_eq!(log.last().map(String::as_str), Some("ack:terminal"));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn fatal_publication_after_term_keeps_custody_and_sends_no_kill() {
    super::cancel_subprocess::require_case(FATAL);
    let _serial = serial_case();
    let ctx = Ctx::new("sv-cancel-fatal");
    let seed = ctx.seed("read,noread", VERSION);
    let rig = Rig::new();
    rig.mode.set(AckMode::Fatal);
    rig.plan([Step::leaves(&[901_004])]);
    let _hooks = rig.install();
    let signals = Rc::new(RefCell::new(Vec::new()));
    let _signal = signal_hook(&rig, false, signals.clone());
    let (probe, requested) = (seed.probe.clone(), Cell::new(false));
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                request_once(&probe, &requested, "2026-11-20T10:22:00Z");
            })),
        )
        .on(OwnerPoint::BeforeDiscover, rig.discover_act(|_| ()));
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let _retained = seams::install_owner_retained(Rc::new(|_| {
        std::panic::resume_unwind(Box::new(super::harness::Retained));
    }));
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Retained);
    started(reply);
    assert_eq!(
        rig.log(),
        ["discover", "signal:Terminate", "ack:survivor-fatal"]
    );
    assert_eq!(signals.borrow().as_slice(), [OwnedSignal::Terminate]);
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    assert!(seed.evidence().cancel.is_some());
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn adoption_followed_by_natural_exit_discovers_nothing() {
    super::cancel_subprocess::require_case(ADOPT);
    let _serial = serial_case();
    let ctx = Ctx::new("sv-cancel-adopt-exit");
    let seed = ctx.seed("read,gate:a,init,text,result,exit:0", VERSION);
    let rig = Rig::new();
    rig.plan([Step::leaves(&[901_005])]);
    let _hooks = rig.install();
    let signals = Rc::new(RefCell::new(Vec::new()));
    let _signal = signal_hook(&rig, false, signals.clone());
    let (probe, requested, gates) = (seed.probe.clone(), Cell::new(false), ctx.cleanup.clone());
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                request_once(&probe, &requested, "2026-11-20T10:23:00Z");
            })),
        )
        .on(OwnerPoint::BeforeDiscover, rig.discover_act(|_| ()))
        .on(
            OwnerPoint::AfterCancelAdopted,
            rig.mark_act("adopted", move |runtime| {
                gates.gates.borrow_mut().open("a");
                wait_for("natural exit", Duration::from_secs(20), || {
                    super::owner_cases::exited(runtime)
                });
            }),
        );
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Settled(0));
    started(reply);
    assert!(
        signals.borrow().is_empty(),
        "no signal after an observed exit"
    );
    let log = rig.log();
    assert!(!log.iter().any(|e| e == "discover"), "{log:?}");
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
    let finished = report(&seed.probe, true).unwrap();
    assert_eq!(finished["items"].as_array().unwrap().len(), 0);
    assert_eq!(
        reasons(&finished),
        strings(&["root_exited_unattributable", "sampling_interval"])
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn exit_during_the_signal_stops_discovery_for_good() {
    super::cancel_subprocess::require_case(EXIT);
    let _serial = serial_case();
    let ctx = Ctx::new("sv-cancel-exit-in-signal");
    let seed = ctx.seed("read,gate:a,init,text,result,eofwait,exit:0", VERSION);
    let rig = Rig::new();
    rig.plan([Step::leaves(&[901_006]), Step::leaves(&[901_007])]);
    let _hooks = rig.install();
    let events = rig.events.clone();
    let gates = ctx.cleanup.clone();
    // The agent exits while the signal is being delivered: the hook releases its gate and
    // pretends the signal was sent.
    let _signal = seams::install_cancel_signal(Rc::new(move |_, signal| {
        events.borrow_mut().push(format!("signal:{signal:?}"));
        gates.gates.borrow_mut().open("a");
        Some(Ok(SignalOutcome::Sent))
    }));
    let (probe, requested) = (seed.probe.clone(), Cell::new(false));
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                request_once(&probe, &requested, "2026-11-20T10:24:00Z");
            })),
        )
        .on(OwnerPoint::BeforeDiscover, rig.discover_act(|_| ()))
        .on(
            OwnerPoint::AfterFinalScan,
            rig.mark_act("after-final-scan", |_| ()),
        );
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Settled(0));
    started(reply);
    let log = rig.log();
    let signal = log.iter().position(|e| e == "signal:Terminate").unwrap();
    assert_eq!(
        log.iter().take(signal).filter(|e| *e == "discover").count(),
        1,
        "exactly one discovery before the TERM: {log:?}"
    );
    let last_scan = log.iter().position(|e| e == "after-final-scan").unwrap();
    assert!(
        !log[last_scan..].iter().any(|e| e == "discover"),
        "no discovery once the exit was observed: {log:?}"
    );
    assert!(script.arrivals(OwnerPoint::BeforeDiscover) <= 2);
    assert_eq!(log.last().map(String::as_str), Some("ack:terminal"));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn cancel_time_discovery_defers_the_periodic_scan() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_cancel_cases::cancel_time_discovery_defers_the_periodic_scan",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-cancel-defer");
    let seed = ctx.seed("read,gate:a,init,text,result,eofwait,exit:0", VERSION);
    let rig = Rig::new();
    rig.plan([Step::leaves(&[901_010]), Step::leaves(&[901_011])]);
    let _hooks = rig.install();
    let signals = Rc::new(RefCell::new(Vec::new()));
    let _signal = signal_hook(&rig, false, signals);
    let (probe, requested, gates) = (seed.probe.clone(), Cell::new(false), ctx.cleanup.clone());
    let times: Rc<RefCell<Vec<std::time::Instant>>> = Rc::default();
    let seen = times.clone();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                request_once(&probe, &requested, "2026-11-20T10:25:00Z");
            })),
        )
        .on(
            OwnerPoint::BeforeDiscover,
            rig.discover_act(move |_| {
                let mut seen = seen.borrow_mut();
                seen.push(std::time::Instant::now());
                // The agent stays gated (alive) until the second discovery, so the case
                // does not depend on how fast a process exits.
                if seen.len() == 2 {
                    gates.gates.borrow_mut().open("a");
                }
            }),
        );
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Settled(0));
    started(reply);
    let times = times.borrow();
    assert!(
        times.len() >= 2,
        "the agent stays live, so the periodic scan runs again"
    );
    // The discovery done for the TERM counts as the scan: neither the same tick nor anything
    // before the deferred deadline repeats it.
    let gap = times[1].duration_since(times[0]);
    assert!(
        gap >= Duration::from_millis(490),
        "a second discovery came {gap:?} after the TERM-time one: {:?}",
        rig.log()
    );
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
}
