//! Deterministic owner cancellation acceptance cases.
use super::{
    harness::{Ctx, WriterConfig},
    owner_case::{Act, Outcome, Script, drive_case, start_owner, with_case},
    owner_cases::started,
    serial_case,
};
use crate::task_runtime::seams::{self, OwnerPoint};
use std::{cell::Cell, rc::Rc, time::Duration};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;

fn request_cancel_once(probe: &super::harness::Probe, requested: &Cell<bool>, at: &str) {
    if requested.replace(true) {
        return;
    }
    let request = hf_domain::task_lifecycle::CancelRequest {
        binding: probe.binding.clone(),
        reason: "user_requested".into(),
        requested_at: at.into(),
    };
    assert!(matches!(
        probe
            .store()
            .request_cancel(&request, super::harness::deadline()),
        Ok(hf_domain::task_lifecycle::CancelRequestOutcome::Requested(
            _
        ))
    ));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn empty_cancel_poll_keeps_the_cached_envelope_valid_for_later_capture_and_finish() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_cases::empty_cancel_poll_keeps_the_cached_envelope_valid_for_later_capture_and_finish",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("empty-cancel-poll");
    use hf_domain::task_runtime::WriterOutcome;

    let seed = ctx.seed("read,gate:a,init,text,result,gate:b,exit:0", VERSION);
    let gates = ctx.cleanup.clone();
    let poll_seen = Rc::new(Cell::new(false));
    let capture_seen = Rc::new(Cell::new(false));
    let observed_poll = poll_seen.clone();
    let observed_capture = capture_seen.clone();
    let _ack_hook = seams::install_owner_ack(Rc::new(move |ack| {
        if ack.outcome == WriterOutcome::NoRequest && !observed_poll.replace(true) {
            gates.gates.borrow_mut().open("a");
        }
        if ack.stdout_end > 0 && !observed_capture.replace(true) {
            gates.gates.borrow_mut().open("b");
        }
        Ok(ack)
    }));
    let script = Rc::new(Script::default());
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Settled(0));
    assert_eq!(started(reply), seed.binding.task.as_str());
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
    assert!(seed.evidence().cancel.is_none());
    assert!(
        poll_seen.get(),
        "empty poll acknowledgement opened the first gate"
    );
    assert!(
        capture_seen.get(),
        "capture acknowledgement opened the exit gate"
    );
    assert!(script.arrivals(OwnerPoint::BeforeCancelPoll) > 0);
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn adopted_request_signals_the_original_child_once_and_finishes_cancelled() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_cases::adopted_request_signals_the_original_child_once_and_finishes_cancelled",
    );
    use hf_domain::task_lifecycle::CancelRequest;
    use hf_platform::process::OwnedSignal;

    let _serial = serial_case();
    let ctx = Ctx::new("cancel-term");
    let seed = ctx.seed("read,gate:a,init,text,result,eofwait,exit:0", VERSION);
    let probe = seed.probe.clone();
    let requested = Cell::new(false);
    let signals = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen_signals = signals.clone();
    let script = Rc::new(Script::default()).on(
        OwnerPoint::BeforeCancelPoll,
        Act::Pause(Box::new(move |_| {
            if !requested.replace(true) {
                let request = CancelRequest {
                    binding: probe.binding.clone(),
                    reason: "user_requested".into(),
                    requested_at: "2026-11-20T10:02:00Z".into(),
                };
                assert!(matches!(
                    probe
                        .store()
                        .request_cancel(&request, super::harness::deadline()),
                    Ok(hf_domain::task_lifecycle::CancelRequestOutcome::Requested(
                        _
                    ))
                ));
            }
        })),
    );
    let _signal_hook = seams::install_cancel_signal(Rc::new(move |_, signal| {
        seen_signals.borrow_mut().push(signal);
        None
    }));
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Settled(0));
    started(reply);
    let evidence = seed.evidence();
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
    assert_eq!(
        evidence.cancel.as_ref().map(|intent| intent.sequence),
        Some(1)
    );
    assert_eq!(signals.borrow().as_slice(), [OwnedSignal::Terminate]);
    let status_text = seed.status_text().unwrap();
    assert!(status_text.contains("\"exit_code\":-15"));
    assert_eq!(
        seed.probe
            .store()
            .read_lifecycle(&seed.binding, super::harness::deadline())
            .unwrap()
            .unwrap()
            .cancel,
        evidence.cancel
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn kill_escalation_uses_five_second_boundary_and_occurs_once() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_cases::kill_escalation_uses_five_second_boundary_and_occurs_once",
    );
    use hf_domain::task_lifecycle::CancelRequest;
    use hf_platform::process::{OwnedSignal, SignalOutcome};

    let _serial = serial_case();
    let ctx = Ctx::new("cancel-kill-boundary");
    let seed = ctx.seed(
        "read,gate:a,init,text,result,gate:b,eofwait,exit:0",
        VERSION,
    );
    let probe = seed.probe.clone();
    let requested = Cell::new(false);
    let signals = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen_signals = signals.clone();
    let _signal_hook = seams::install_cancel_signal(Rc::new(move |_, signal| {
        seen_signals.borrow_mut().push(signal);
        Some(Ok(SignalOutcome::Sent))
    }));
    let callback_signals = signals.clone();
    let gates = ctx.cleanup.clone();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                if !requested.replace(true) {
                    let request = CancelRequest {
                        binding: probe.binding.clone(),
                        reason: "user_requested".into(),
                        requested_at: "2026-11-20T10:04:00Z".into(),
                    };
                    assert!(matches!(
                        probe
                            .store()
                            .request_cancel(&request, super::harness::deadline()),
                        Ok(hf_domain::task_lifecycle::CancelRequestOutcome::Requested(
                            _
                        ))
                    ));
                }
            })),
        )
        .on(
            OwnerPoint::AfterCancelSignal,
            Act::Pause(Box::new(move |runtime| {
                let attempts: Vec<_> = callback_signals.borrow().clone();
                match attempts.as_slice() {
                    [OwnedSignal::Terminate] => {
                        let adopted = runtime.cancel.adopted_at_for_test().unwrap();
                        runtime
                            .control_cancel(adopted + Duration::from_millis(4_999))
                            .unwrap();
                        assert_eq!(callback_signals.borrow().len(), 1);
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
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn identity_mismatch_refusals_keep_owner_custody_until_child_exit() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_cases::identity_mismatch_refusals_keep_owner_custody_until_child_exit",
    );
    use hf_domain::process::{IdentityObservation, ProcessExit};
    use hf_platform::process::{OwnedSignal, SignalOutcome};

    let _serial = serial_case();
    let ctx = Ctx::new("cancel-identity-mismatch");
    let seed = ctx.seed(
        "read,gate:a,init,text,result,gate:b,eofwait,exit:0",
        VERSION,
    );
    let probe = seed.probe.clone();
    let custody_probe = seed.probe.clone();
    let requested = Cell::new(false);
    let signals = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen_signals = signals.clone();
    let _signal_hook = seams::install_cancel_signal(Rc::new(move |identity, signal| {
        seen_signals.borrow_mut().push((identity.clone(), signal));
        Some(Ok(SignalOutcome::Refused(IdentityObservation::Mismatch)))
    }));
    let callback_signals = signals.clone();
    let gates = ctx.cleanup.clone();
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                request_cancel_once(&probe, &requested, "2026-11-20T10:08:00Z");
            })),
        )
        .on(
            OwnerPoint::AfterCancelSignal,
            Act::Pause(Box::new(move |runtime| {
                let attempts: Vec<_> = callback_signals.borrow().clone();
                match attempts.as_slice() {
                    [(_, OwnedSignal::Terminate)] => {
                        let adopted = runtime.cancel.adopted_at_for_test().unwrap();
                        runtime
                            .control_cancel(adopted + Duration::from_millis(4_999))
                            .unwrap();
                        assert_eq!(callback_signals.borrow().len(), 1);
                        runtime
                            .control_cancel(adopted + Duration::from_secs(5))
                            .unwrap();
                    }
                    [(_, OwnedSignal::Terminate), (_, OwnedSignal::Kill)] => {
                        assert_eq!(
                            runtime.agent.as_mut().unwrap().try_wait().unwrap(),
                            ProcessExit::Unobserved
                        );
                        assert_eq!(custody_probe.task_status().as_deref(), Some("running"));
                        gates.gates.borrow_mut().open("a");
                        gates.gates.borrow_mut().open("b");
                    }
                    other => panic!("unexpected signal attempts: {other:?}"),
                }
            })),
        );
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Settled(0));
    started(reply);
    let evidence = seed.evidence();
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
    assert_eq!(
        signals.borrow().as_slice(),
        [
            (
                evidence.ownership.child.clone().unwrap(),
                OwnedSignal::Terminate
            ),
            (evidence.ownership.child.unwrap(), OwnedSignal::Kill),
        ]
    );
}
