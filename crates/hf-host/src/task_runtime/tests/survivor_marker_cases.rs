//! Marker publication edge cases: an unrecordable marker flushes what is pending, and a fatal
//! marker acknowledgement retains the owner without a terminal publication.
use super::{
    ack_loss::retain_with,
    harness::{Ctx, Script, WriterConfig, start_owner},
    serial_case,
    survivor_owner_cases::{GATED, VERSION, drive, release_on_first_discovery, status_of},
    survivor_rig::{AckMode, Rig, Step, reasons, report, strings},
};
use crate::task_runtime::seams::OwnerPoint;
use std::{rc::Rc, time::Instant};

const GATED_DELAYED: &str = "read,init,gate:a,sleep:700,text,result,eofwait,exit:0";

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_unrecordable_marker_is_skipped_locally_and_nothing_is_sent() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_marker_cases::an_unrecordable_marker_is_skipped_locally_and_nothing_is_sent",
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
    let _scan_clock = crate::task_runtime::seams::install_survivor_scan_clock(Instant::now());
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
fn an_unrecordable_marker_still_flushes_the_pending_archive_before_the_terminal() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_marker_cases::an_unrecordable_marker_still_flushes_the_pending_archive_before_the_terminal",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-flush-nomarker");
    let seed = ctx.seed(GATED_DELAYED, VERSION);
    let rig = Rig::new();
    // The first publication is skipped (pending) and the marker cannot be recorded.
    rig.mode.set(AckMode::SkipOnce);
    rig.plan([Step {
        leaves: vec![900_010],
        newest: Some(u64::MAX),
        ..Step::default()
    }]);
    let _hooks = rig.install();
    let _scan_clock = crate::task_runtime::seams::install_survivor_scan_clock(Instant::now());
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
    assert_eq!(log[..2], ["discover", "ack:survivor-skipped"], "{log:?}");
    assert_eq!(
        log[log.len() - 2..],
        ["ack:survivor", "ack:terminal"],
        "the pending archive is flushed just before the terminal: {log:?}"
    );
    assert_eq!(script.arrivals(OwnerPoint::AfterFinalScan), 0);
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
    // The flush stored the recorded item, so a read reports the evidence, not its absence.
    let finished = report(&seed.probe, true).unwrap();
    assert_eq!(
        reasons(&finished),
        strings(&["evidence_unavailable", "root_exited_unattributable"]),
        "its stamps are ahead of any clock, so a reader cannot use them"
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_fatal_marker_acknowledgement_retains_the_owner_and_publishes_no_terminal() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::survivor_marker_cases::a_fatal_marker_acknowledgement_retains_the_owner_and_publishes_no_terminal",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sv-fatal-marker");
    let seed = ctx.seed(GATED_DELAYED, VERSION);
    let rig = Rig::new();
    // Publication 1 is the discovery, publication 2 is the marker.
    rig.mode.set(AckMode::FatalOnNth(2));
    rig.plan([Step::leaves(&[900_011])]);
    let _hooks = rig.install();
    let _scan_clock = crate::task_runtime::seams::install_survivor_scan_clock(Instant::now());
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeDiscover,
            release_on_first_discovery(&ctx, &rig),
        )
        .on(
            OwnerPoint::AfterFinalScan,
            rig.mark_act("after-final-scan", |_| ()),
        );
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let _ = retain_with(&ctx, &seed, &script, case);

    assert_eq!(
        rig.log(),
        ["discover", "ack:survivor", "ack:survivor-fatal"]
    );
    assert_eq!(script.arrivals(OwnerPoint::AfterFinalScan), 0);
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    assert_eq!(status_of(&seed.probe), "running");
}
