//! Owner survivor reporting: the final marker, publication outcomes and the discovery gate,
//! observed through the owner's own acknowledgements and the stored binding a status read sees.
use super::{
    harness::{
        Act, Ctx, Outcome, Probe, Script, Seed, WriterConfig, drive_case, start_owner, with_case,
    },
    owner_cases::{exited, started, wait_for},
    serial_case,
    survivor_rig::{Rig, Step, binding, micros_now, reasons, report, strings},
};
use crate::task_runtime::seams::OwnerPoint;
use hf_domain::survivor::ReportingBinding;
use hf_interfaces::survivor::Report;
use std::{cell::RefCell, rc::Rc, time::Duration};

pub(super) const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;
pub(super) const GATED: &str = "read,init,gate:a,text,result,eofwait,exit:0";
const SHORT: &str = "read,init,text,result,exit:0";

/// The status and the report a read saw while the terminal publication was pending.
type Seen = (String, Option<Report>);

fn final_scan(report: &Report) -> (u64, u64) {
    let mark = &report["final_scan"];
    (
        mark["at"].as_u64().unwrap(),
        mark["sequence"].as_u64().unwrap(),
    )
}

pub(super) fn status_of(probe: &Probe) -> String {
    match binding(probe) {
        ReportingBinding::Bound(context) => context.status,
        other => panic!("not bound: {other:?}"),
    }
}

/// Drives the owner to its terminal publication and returns the task id the owner started.
pub(super) fn drive(ctx: &Ctx, seed: &Seed, script: &Rc<Script>) {
    let case = start_owner(ctx, seed, &WriterConfig::default(), script, None);
    let (outcome, reply) = with_case(ctx, case, |case| drive_case(&mut case.runtime));
    assert_eq!(outcome, Outcome::Settled(0));
    assert_eq!(started(reply), seed.binding.task.as_str());
}

/// The first discovery opens the agent's gate, so the exit follows the first scan.
pub(super) fn release_on_first_discovery(ctx: &Ctx, rig: &Rig) -> Act {
    let gates = ctx.cleanup.clone();
    let opened = std::cell::Cell::new(false);
    rig.discover_act(move |_| {
        if !opened.replace(true) {
            gates.gates.borrow_mut().open("a");
        }
    })
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn marker_is_recorded_once_between_the_last_discovery_and_the_terminal_publication() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_owner_cases::marker_is_recorded_once_between_the_last_discovery_and_the_terminal_publication",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-marker-once");
    let seed = ctx.seed(GATED, VERSION);
    let rig = Rig::new();
    rig.plan([Step::leaves(&[900_001])]);
    let _hooks = rig.install();
    let at_marker: Rc<RefCell<Option<Seen>>> = Rc::default();
    let (probe, seen) = (seed.probe.clone(), at_marker.clone());
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeDiscover,
            release_on_first_discovery(&ctx, &rig),
        )
        .on(
            OwnerPoint::AfterFinalScan,
            rig.mark_act("after-final-scan", move |runtime| {
                // After the finalization no discovery runs, whatever the clock says.
                assert!(runtime.discover_survivors().unwrap().is_none());
                *seen.borrow_mut() = Some((status_of(&probe), report(&probe, false)));
            }),
        );
    drive(&ctx, &seed, &script);

    assert_eq!(
        rig.log(),
        [
            "discover",
            "ack:survivor",
            "ack:survivor",
            "after-final-scan",
            "ack:terminal"
        ],
        "one discovery publication, one marker, the terminal last and nothing after it"
    );
    assert_eq!(script.arrivals(OwnerPoint::AfterFinalScan), 1);
    let (status, running) = at_marker.borrow().clone().unwrap();
    assert_eq!(status, "running");
    let running = running.unwrap();
    assert_eq!(
        reasons(&running),
        strings(&[
            "refresh_incomplete",
            "root_exited_unattributable",
            "sampling_interval"
        ])
    );
    assert_eq!(running["items"].as_array().unwrap().len(), 1);
    let marker = final_scan(&running);
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
    assert_eq!(status_of(&seed.probe), "completed");
    let finished = report(&seed.probe, true).unwrap();
    assert_eq!(
        final_scan(&finished),
        marker,
        "the marker is never rewritten"
    );
    assert_eq!(
        reasons(&finished),
        strings(&[
            "refresh_incomplete",
            "root_exited_unattributable",
            "sampling_interval"
        ])
    );
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn zero_item_archive_is_created_for_the_marker_when_nothing_was_discovered() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_owner_cases::zero_item_archive_is_created_for_the_marker_when_nothing_was_discovered",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-zero-item");
    let seed = ctx.seed(GATED, VERSION);
    let rig = Rig::new();
    let _hooks = rig.install();
    let script = Rc::new(Script::default()).on(
        OwnerPoint::BeforeDiscover,
        release_on_first_discovery(&ctx, &rig),
    );
    drive(&ctx, &seed, &script);

    assert_eq!(
        rig.log(),
        ["discover", "ack:survivor", "ack:terminal"],
        "an empty scan stores nothing; the marker creates the archive"
    );
    let finished = report(&seed.probe, true).unwrap();
    assert_eq!(finished["items"].as_array().unwrap().len(), 0);
    assert_eq!(finished["state"], "unknown");
    assert_eq!(finished["inventory"], "unknown");
    assert_eq!(
        reasons(&finished),
        strings(&["root_exited_unattributable", "sampling_interval"])
    );
    assert!(finished["final_scan"].is_object());
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn skipped_marker_acknowledgement_never_blocks_the_terminal() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_owner_cases::skipped_marker_acknowledgement_never_blocks_the_terminal",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-skipped-marker");
    let seed = ctx.seed(GATED, VERSION);
    let rig = Rig::new();
    rig.mode.set(super::survivor_rig::AckMode::Skip);
    rig.plan([Step::leaves(&[900_002])]);
    let _hooks = rig.install();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeDiscover,
            release_on_first_discovery(&ctx, &rig),
        )
        .on(
            OwnerPoint::AfterFinalScan,
            rig.mark_act("after-final-scan", |_| ()),
        );
    drive(&ctx, &seed, &script);

    assert_eq!(
        rig.log(),
        [
            "discover",
            "ack:survivor-skipped",
            "ack:survivor-skipped",
            "after-final-scan",
            "ack:terminal"
        ]
    );
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_pending_archive_is_flushed_by_the_marker_exchange() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_owner_cases::a_pending_archive_is_flushed_by_the_marker_exchange",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-flush");
    let seed = ctx.seed(GATED, VERSION);
    let rig = Rig::new();
    rig.mode.set(super::survivor_rig::AckMode::SkipOnce);
    rig.plan([Step::leaves(&[900_003])]);
    let _hooks = rig.install();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeDiscover,
            release_on_first_discovery(&ctx, &rig),
        )
        .on(
            OwnerPoint::AfterFinalScan,
            rig.mark_act("after-final-scan", |_| ()),
        );
    drive(&ctx, &seed, &script);

    let log = rig.log();
    assert_eq!(log[..2], ["discover", "ack:survivor-skipped"]);
    assert_eq!(log[log.len() - 2..], ["after-final-scan", "ack:terminal"]);
    let published: Vec<_> = log.iter().filter(|e| *e == "ack:survivor").collect();
    assert!(
        !published.is_empty(),
        "the pending archive is published again: {log:?}"
    );
    let finished = report(&seed.probe, true).unwrap();
    assert_eq!(finished["items"].as_array().unwrap().len(), 1);
    assert!(finished["final_scan"].is_object());
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_unrecordable_marker_is_skipped_locally_and_nothing_is_sent() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_owner_cases::an_unrecordable_marker_is_skipped_locally_and_nothing_is_sent",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-invalid-marker");
    let seed = ctx.seed(GATED, VERSION);
    let rig = Rig::new();
    // The newest stamp is the largest the encoding holds, so no later sequence exists.
    rig.plan([Step {
        leaves: vec![900_004],
        newest: Some(u64::MAX),
        ..Step::default()
    }]);
    let _hooks = rig.install();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeDiscover,
            release_on_first_discovery(&ctx, &rig),
        )
        .on(
            OwnerPoint::AfterFinalScan,
            rig.mark_act("after-final-scan", |_| ()),
        );
    drive(&ctx, &seed, &script);

    assert_eq!(
        rig.log(),
        ["discover", "ack:survivor", "ack:terminal"],
        "no marker exchange: the archive would not validate"
    );
    assert_eq!(script.arrivals(OwnerPoint::AfterFinalScan), 0);
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
    // A reader whose clock precedes the recorded stamps reports the evidence unusable.
    let finished = report(&seed.probe, true).unwrap();
    assert_eq!(
        reasons(&finished),
        strings(&["evidence_unavailable", "root_exited_unattributable"])
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_exit_seen_before_the_first_scan_never_discovers() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_owner_cases::an_exit_seen_before_the_first_scan_never_discovers",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-exit-before-scan");
    let seed = ctx.seed(SHORT, VERSION);
    let rig = Rig::new();
    rig.plan([Step::leaves(&[900_005])]);
    let _hooks = rig.install();
    let events = rig.events.clone();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeDiscover,
            rig.mark_act("late-discovery", |_| ()),
        )
        .on(
            OwnerPoint::BeforeStarted,
            Act::Pause(Box::new(move |runtime| {
                wait_for("agent exit", Duration::from_secs(20), || exited(runtime));
                assert!(runtime.discover_survivors().unwrap().is_none());
                runtime.collect_survivors().unwrap();
                events.borrow_mut().push("checked".into());
            })),
        );
    drive(&ctx, &seed, &script);

    assert_eq!(script.arrivals(OwnerPoint::BeforeDiscover), 0);
    assert_eq!(
        rig.log().first().map(String::as_str),
        Some("checked"),
        "{:?}",
        rig.log()
    );
    // The marker alone is recorded: no observation is invented after the exit.
    let finished = report(&seed.probe, true).unwrap();
    assert_eq!(finished["items"].as_array().unwrap().len(), 0);
    assert_eq!(
        reasons(&finished),
        strings(&["root_exited_unattributable", "sampling_interval"])
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn running_task_with_a_marker_reads_and_cancels_validly_then_completes() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_owner_cases::running_task_with_a_marker_reads_and_cancels_validly_then_completes",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-r2-1-complete");
    let seed = ctx.seed(GATED, VERSION);
    let rig = Rig::new();
    rig.plan([Step::leaves(&[900_006])]);
    let _hooks = rig.install();
    let probe = seed.probe.clone();
    let observed: Rc<RefCell<Vec<(String, bool, Report)>>> = Rc::default();
    let seen = observed.clone();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeDiscover,
            release_on_first_discovery(&ctx, &rig),
        )
        .on(
            OwnerPoint::AfterFinalScan,
            Act::Pause(Box::new(move |_| {
                // Root exited, terminal publication pending: a status read.
                let status = status_of(&probe);
                seen.borrow_mut()
                    .push((status.clone(), false, report(&probe, false).unwrap()));
                // A cancel request that loses to the exit reads the same state.
                let request = hf_domain::task_lifecycle::CancelRequest {
                    binding: probe.binding.clone(),
                    reason: "user_requested".into(),
                    requested_at: "2026-11-20T10:12:00Z".into(),
                };
                let outcome = probe
                    .store()
                    .request_cancel(&request, super::harness::deadline())
                    .unwrap();
                assert!(matches!(
                    outcome,
                    hf_domain::task_lifecycle::CancelRequestOutcome::Requested(_)
                ));
                seen.borrow_mut()
                    .push((status_of(&probe), false, report(&probe, false).unwrap()));
            })),
        );
    drive(&ctx, &seed, &script);

    let observed = observed.borrow();
    assert_eq!(observed.len(), 2);
    for (status, terminal, report) in observed.iter() {
        assert_eq!(status, "running");
        assert!(!terminal);
        assert_eq!(
            reasons(report),
            strings(&[
                "refresh_incomplete",
                "root_exited_unattributable",
                "sampling_interval"
            ])
        );
        assert!(report["final_scan"].is_object());
    }
    let first = final_scan(&observed[0].2);
    assert_eq!(first, final_scan(&observed[1].2));
    // The cancel request lost the race with the exit: it was never adopted.
    let finished = report(&seed.probe, true).unwrap();
    assert_eq!(final_scan(&finished), first);
    assert!(!reasons(&finished).contains(&"final_scan_not_recorded".to_owned()));
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
    assert!(seed.evidence().cancel.is_none());
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn running_task_with_a_marker_stays_valid_when_the_terminal_publication_fails() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_owner_cases::running_task_with_a_marker_stays_valid_when_the_terminal_publication_fails",
    );
    use super::ack_loss::retain_with;
    let _serial = serial_case();
    let ctx = Ctx::new("sv-r2-1-fail");
    let seed = ctx.seed(GATED, VERSION);
    let rig = Rig::new();
    rig.plan([Step::leaves(&[900_007])]);
    let _hooks = rig.install();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeDiscover,
            release_on_first_discovery(&ctx, &rig),
        )
        .on(OwnerPoint::AfterFinalScan, Act::Fail);
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let _ = retain_with(&ctx, &seed, &script, case);

    assert_eq!(seed.task_status().as_deref(), Some("running"));
    assert_eq!(status_of(&seed.probe), "running");
    let persisted = report(&seed.probe, false).unwrap();
    assert_eq!(
        reasons(&persisted),
        strings(&[
            "refresh_incomplete",
            "root_exited_unattributable",
            "sampling_interval"
        ])
    );
    assert!(persisted["final_scan"].is_object());
    assert_eq!(persisted["items"].as_array().unwrap().len(), 1);
    assert!(micros_now() >= persisted["at"].as_u64().unwrap());
}
