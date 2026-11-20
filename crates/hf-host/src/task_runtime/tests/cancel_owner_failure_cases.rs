//! Owner cancellation failures and retained custody cases.
use super::{
    harness::{Ctx, WriterConfig},
    owner_case::{Act, Outcome, Script, drive_case, start_owner, with_case},
    owner_cases::started,
    serial_case,
};
use crate::task_runtime::seams::{self, OwnerPoint};
use std::{cell::Cell, rc::Rc};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;

fn unwind_on_owner_retention() -> impl Drop {
    seams::install_owner_retained(Rc::new(|_| {
        std::panic::resume_unwind(Box::new(super::harness::Retained));
    }))
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn failure_after_term_retains_child_and_prevents_kill_escalation() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_failure_cases::failure_after_term_retains_child_and_prevents_kill_escalation",
    );
    use hf_domain::task_lifecycle::CancelRequest;
    use hf_platform::process::{OwnedSignal, SignalOutcome};

    let _serial = serial_case();
    let ctx = Ctx::new("cancel-after-term-failure");
    let seed = ctx.seed("read,noread", VERSION);
    let probe = seed.probe.clone();
    let requested = Cell::new(false);
    let signals = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen_signals = signals.clone();
    let _signal_hook = seams::install_cancel_signal(Rc::new(move |_, signal| {
        seen_signals.borrow_mut().push(signal);
        Some(Ok(SignalOutcome::Sent))
    }));
    let script = Rc::new(Script::default())
        .on(
            OwnerPoint::BeforeCancelPoll,
            Act::Pause(Box::new(move |_| {
                if !requested.replace(true) {
                    let request = CancelRequest {
                        binding: probe.binding.clone(),
                        reason: "user_requested".into(),
                        requested_at: "2026-11-20T10:09:00Z".into(),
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
        .on(OwnerPoint::AfterCancelSignal, Act::Fail);
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let _retained_hook = unwind_on_owner_retention();
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Retained);
    assert_eq!(started(reply), seed.binding.task.as_str());
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    assert!(seed.evidence().cancel.is_some());
    assert_eq!(signals.borrow().as_slice(), [OwnedSignal::Terminate]);
}

fn bad_adoption_ack_retains_without_advancing_the_owner_cache(mismatch: bool) {
    use hf_domain::{task_lifecycle::CancelRequest, task_runtime::WriterOutcome};
    use std::{any::Any, cell::RefCell};

    let _serial = serial_case();
    let ctx = Ctx::new(if mismatch {
        "cancel-mismatched-ack"
    } else {
        "cancel-illegal-ack"
    });
    let seed = ctx.seed("read,noread", VERSION);
    let probe = seed.probe.clone();
    let installed = Rc::new(RefCell::new(None::<Box<dyn Any>>));
    let keep_hook = installed.clone();
    let before_revision = Rc::new(Cell::new(None));
    let record_revision = before_revision.clone();
    let requested = Cell::new(false);
    let signals = Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed_signals = signals.clone();
    let _signal_hook = seams::install_cancel_signal(Rc::new(move |_, signal| {
        observed_signals.borrow_mut().push(signal);
        Some(Ok(hf_platform::process::SignalOutcome::Sent))
    }));
    let script = Rc::new(Script::default()).on(
        OwnerPoint::BeforeCancelPoll,
        Act::Pause(Box::new(move |runtime| {
            record_revision.set(runtime.envelope.as_ref().map(|envelope| envelope.revision));
            if !requested.replace(true) {
                let request = CancelRequest {
                    binding: probe.binding.clone(),
                    reason: "user_requested".into(),
                    requested_at: if mismatch {
                        "2026-11-20T10:05:00Z"
                    } else {
                        "2026-11-20T10:03:00Z"
                    }
                    .into(),
                };
                assert!(matches!(
                    probe
                        .store()
                        .request_cancel(&request, super::harness::deadline()),
                    Ok(hf_domain::task_lifecycle::CancelRequestOutcome::Requested(
                        _
                    ))
                ));
                *keep_hook.borrow_mut() = Some(Box::new(seams::install_owner_ack(Rc::new(
                    move |mut ack| {
                        if mismatch {
                            ack.envelope.revision += 1;
                        } else {
                            ack.outcome = WriterOutcome::Plain;
                        }
                        Ok(ack)
                    },
                ))));
            }
        })),
    );
    let case = start_owner(&ctx, &seed, &WriterConfig::default(), &script, None);
    let _retained_hook = unwind_on_owner_retention();
    let (outcome, reply) = with_case(&ctx, case, |case| {
        let result = drive_case(&mut case.runtime);
        let cached = case.runtime.envelope.as_ref().unwrap().revision;
        assert_eq!(Some(cached), before_revision.get());
        result
    });

    assert_eq!(outcome, Outcome::Retained);
    assert_eq!(started(reply), seed.binding.task.as_str());
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    assert!(
        seed.evidence().cancel.is_some(),
        "writer committed adoption before the ack was rejected"
    );
    assert!(
        signals.borrow().is_empty(),
        "an unacknowledged adoption must not signal"
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn illegal_adoption_ack_retains_without_advancing_the_owner_cache() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_failure_cases::illegal_adoption_ack_retains_without_advancing_the_owner_cache",
    );
    bad_adoption_ack_retains_without_advancing_the_owner_cache(false);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn mismatched_adoption_envelope_retains_without_advancing_the_owner_cache() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_failure_cases::mismatched_adoption_envelope_retains_without_advancing_the_owner_cache",
    );
    bad_adoption_ack_retains_without_advancing_the_owner_cache(true);
}

fn writer_cancel_failure_retains(mode: &'static str) {
    use crate::task_runtime::seams::WriterPollStage;
    use hf_domain::task_lifecycle::CancelRequest;
    use std::sync::{Arc, Mutex};

    let _serial = serial_case();
    let ctx = Ctx::new(match mode {
        "read" => "cancel-read-failure",
        _ => "cancel-adopt-failure",
    });
    let seed = ctx.seed("read,noread", VERSION);
    let probe = seed.probe.clone();
    let requested = Cell::new(false);
    let observed_poll = Arc::new(Mutex::new(Vec::new()));
    let record_poll = observed_poll.clone();
    let expected_stage = if mode == "read" {
        WriterPollStage::BeforeRead
    } else {
        WriterPollStage::BeforeAdopt
    };
    let config = WriterConfig {
        writer_poll: Some(Arc::new(move |stage, poisoned| {
            record_poll.lock().unwrap().push((stage, poisoned));
            stage == expected_stage
        })),
        ..WriterConfig::default()
    };
    let signals = Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed_signals = signals.clone();
    let _signal_hook = seams::install_cancel_signal(Rc::new(move |_, signal| {
        observed_signals.borrow_mut().push(signal);
        Some(Ok(hf_platform::process::SignalOutcome::Sent))
    }));
    let script = Rc::new(Script::default()).on(
        OwnerPoint::BeforeCancelPoll,
        Act::Pause(Box::new(move |_| {
            if requested.replace(true) {
                return;
            }
            let request = CancelRequest {
                binding: probe.binding.clone(),
                reason: "user_requested".into(),
                requested_at: "2026-11-20T10:06:00Z".into(),
            };
            probe
                .store()
                .request_cancel(&request, super::harness::deadline())
                .unwrap();
        })),
    );
    let case = start_owner(&ctx, &seed, &config, &script, None);
    let _retained_hook = unwind_on_owner_retention();
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));

    assert_eq!(outcome, Outcome::Retained);
    assert_eq!(started(reply), seed.binding.task.as_str());
    assert_eq!(seed.task_status().as_deref(), Some("running"));
    let expected_trace = if mode == "read" {
        vec![(WriterPollStage::BeforeRead, false)]
    } else {
        vec![
            (WriterPollStage::BeforeRead, false),
            (WriterPollStage::BeforeAdopt, true),
        ]
    };
    assert_eq!(observed_poll.lock().unwrap().as_slice(), expected_trace);
    assert!(seed.evidence().cancel.is_none());
    assert!(signals.borrow().is_empty());
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn corrupt_pending_request_read_retains_without_cancelling() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_failure_cases::corrupt_pending_request_read_retains_without_cancelling",
    );
    writer_cancel_failure_retains("read");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn failed_atomic_adoption_retains_without_publishing_cancel() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::cancel_owner_failure_cases::failed_atomic_adoption_retains_without_publishing_cancel",
    );
    writer_cancel_failure_retains("adopt");
}
