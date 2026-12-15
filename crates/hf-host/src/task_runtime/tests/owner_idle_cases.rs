//! Original-owner idle-close behavior with a fixture-only typed requirement.
use super::{
    harness::{
        Ctx, Outcome, OwnerCase, Script, WriterConfig, drive_case, start_owner_fixture_idle,
        with_case,
    },
    serial_case,
};
use crate::task_runtime::dispatch_child::Reply;
use crate::task_runtime::seams::{self, OwnerPoint};
use hf_domain::{
    owner_policy::Requirement as FixtureRequirement,
    process::ProcessExit,
    task_lifecycle::{CancelRequest, Completeness, Requirement as StoredRequirement},
    task_runtime::FixtureIdlePolicy,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn isolated(name: &str) {
    super::cancel_subprocess::require_case(&format!(
        "task_runtime::tests::owner_idle_cases::{name}"
    ));
}

const POLICY: FixtureIdlePolicy = FixtureIdlePolicy {
    requirement: FixtureRequirement::Required,
    idle_millis: 40,
};

fn run_fixture(
    name: &str,
    steps: &str,
    policy: FixtureIdlePolicy,
) -> (
    hf_domain::task_lifecycle::ExecutionObservation,
    Option<String>,
    Vec<u8>,
    String,
) {
    let ctx = Ctx::new(name);
    let seed = ctx.seed_fixture_idle(steps, policy);
    let case = start_owner_fixture_idle(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &Rc::new(Script::default()),
        policy,
    );
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(matches!(reply, Some(Ok(Reply::Started(task))) if task == seed.binding.task.as_str()));
    assert_eq!(ctx.fake.starts(), 1);
    assert!(
        super::launch_support::events(&seed)
            .iter()
            .all(|event| event.kind.as_deref() != Some("user_message"))
    );
    let observation = seed.evidence().observation;
    let (stdout, stderr) = ctx.fake.emitted();
    assert_eq!(observation.stdout_end, stdout.len() as u64);
    assert_eq!(observation.stderr_end, stderr.len() as u64);
    (
        observation,
        seed.task_status(),
        stdout,
        seed.status_text().unwrap(),
    )
}

fn drive_bounded(case: &mut OwnerCase) -> Outcome {
    case.runtime.initialize().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if case.runtime.tick().unwrap() {
            return Outcome::Settled(0);
        }
        assert!(
            Instant::now() < until,
            "fixture did not settle within the test bound"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn original_owner_closes_idle_child_and_keeps_final_result_conservative() {
    isolated("original_owner_closes_idle_child_and_keeps_final_result_conservative");
    let _serial = serial_case();
    let (observation, status, stdout, status_text) = run_fixture(
        "owner-idle-required",
        "read,init,text,background_start:job-1,result,background_after_eof:job-1,exit:0",
        POLICY,
    );
    assert!(observation.input_closed);
    assert_eq!(observation.requirement, StoredRequirement::Incidental);
    assert_eq!(observation.obligations, Completeness::Unknown);
    assert!(observation.result.is_none());
    assert!(observation.obligation_witness.is_none());
    assert_eq!(observation.exit, ProcessExit::Code(0));
    assert!(observation.drained);
    assert!(!observation.capture_known_loss);
    assert!(
        stdout
            .windows(b"task_updated".len())
            .any(|w| w == b"task_updated")
    );
    assert!(
        stdout
            .windows(b"task_notification".len())
            .any(|w| w == b"task_notification")
    );
    assert_eq!(status.as_deref(), Some("failed"));
    assert!(!status_text.contains("\"summary\":\""), "{status_text}");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn explicit_incidental_policy_uses_the_same_conservative_cutoff() {
    isolated("explicit_incidental_policy_uses_the_same_conservative_cutoff");
    let _serial = serial_case();
    let policy = FixtureIdlePolicy {
        requirement: FixtureRequirement::Incidental,
        ..POLICY
    };
    let (observation, status, stdout, status_text) = run_fixture(
        "owner-idle-incidental",
        "read,init,text,background_start:job-1,result,background_after_eof:job-1,exit:0",
        policy,
    );
    assert_eq!(status.as_deref(), Some("failed"));
    assert!(!status_text.contains("\"summary\":\""), "{status_text}");
    assert_eq!(observation.requirement, StoredRequirement::Incidental);
    assert_eq!(observation.obligations, Completeness::Unknown);
    assert!(observation.result.is_none() && observation.obligation_witness.is_none());
    assert!(
        stdout
            .windows(b"task_notification".len())
            .any(|w| w == b"task_notification")
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn no_background_closes_naturally_without_waiting_for_idle_timeout() {
    isolated("no_background_closes_naturally_without_waiting_for_idle_timeout");
    let _serial = serial_case();
    let policy = FixtureIdlePolicy {
        idle_millis: 21_600_000,
        ..POLICY
    };
    let (observation, status, stdout, status_text) = run_fixture(
        "owner-idle-natural",
        "read,init,text,result,eofwait,exit:0",
        policy,
    );
    assert_eq!(status.as_deref(), Some("failed"));
    assert!(!status_text.contains("\"summary\":\""), "{status_text}");
    assert!(observation.input_closed && observation.drained);
    assert_eq!(observation.obligations, Completeness::Unknown);
    assert!(observation.result.is_none() && observation.obligation_witness.is_none());
    assert!(
        stdout
            .windows(b"\"type\": \"result\"".len())
            .any(|w| w == b"\"type\": \"result\"")
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_natural_followup_turn_restarts_the_idle_interval() {
    isolated("a_natural_followup_turn_restarts_the_idle_interval");
    let _serial = serial_case();
    let policy = FixtureIdlePolicy {
        idle_millis: 300,
        ..POLICY
    };
    let (observation, status, stdout, status_text) = run_fixture(
        "owner-idle-natural-followup",
        "read,init,background_start:job-1,result,sleep:100,text,result,background_after_eof:job-1,exit:0",
        policy,
    );
    assert_eq!(status.as_deref(), Some("failed"));
    assert!(!status_text.contains("\"summary\":\""), "{status_text}");
    assert_eq!(observation.obligations, Completeness::Unknown);
    assert!(observation.input_closed && observation.drained);
    assert!(observation.result.is_none() && observation.obligation_witness.is_none());
    assert_eq!(
        stdout
            .windows(b"\"type\": \"result\"".len())
            .filter(|w| *w == b"\"type\": \"result\"")
            .count(),
        2
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn partial_background_frame_keeps_owner_input_open_past_the_idle_limit() {
    isolated("partial_background_frame_keeps_owner_input_open_past_the_idle_limit");
    let _serial = serial_case();
    let policy = FixtureIdlePolicy {
        idle_millis: 40,
        ..POLICY
    };
    let ctx = Ctx::new("owner-idle-partial");
    let seed = ctx.seed_fixture_idle(
        "read,init,text,background_start:job-1,result,partial_update_gate:a,background_notification:job-1,exit:0",
        policy,
    );
    let case = start_owner_fixture_idle(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &Rc::new(Script::default()),
        policy,
    );
    let (outcome, reply) = with_case(&ctx, case, |case| {
        case.runtime.initialize().unwrap();
        let prefix = b"\"subtype\":\"task_updated\"";
        let until = Instant::now() + Duration::from_secs(10);
        while !ctx
            .fake
            .emitted()
            .0
            .windows(prefix.len())
            .any(|w| w == prefix)
        {
            assert!(
                Instant::now() < until,
                "fake did not reach the partial event gate"
            );
            case.runtime.tick().unwrap();
            thread::sleep(Duration::from_millis(2));
        }
        let hold = Instant::now() + Duration::from_millis(150);
        while Instant::now() < hold {
            assert!(
                !case.runtime.input_closed,
                "partial frame allowed idle input close"
            );
            case.runtime.tick().unwrap();
            thread::sleep(Duration::from_millis(2));
        }
        ctx.cleanup.gates.borrow_mut().open("a");
        let settle_deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if case.runtime.tick().unwrap() {
                break Outcome::Settled(0);
            }
            assert!(
                Instant::now() < settle_deadline,
                "fixture did not settle after the partial frame was released"
            );
            thread::sleep(Duration::from_millis(2));
        }
    });
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(matches!(reply, Some(Ok(Reply::Started(task))) if task == seed.binding.task.as_str()));
    let evidence = seed.evidence();
    let (stdout, _) = ctx.fake.emitted();
    assert!(evidence.observation.input_closed);
    assert_eq!(evidence.observation.obligations, Completeness::Unknown);
    assert!(
        evidence.observation.result.is_none() && evidence.observation.obligation_witness.is_none()
    );
    assert_eq!(evidence.observation.stdout_end, stdout.len() as u64);
    assert_eq!(seed.task_status().as_deref(), Some("failed"));
    assert!(!seed.status_text().unwrap().contains("\"summary\":\""));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pending_cancel_prevents_idle_cutoff_and_remains_the_terminal_outcome() {
    isolated("pending_cancel_prevents_idle_cutoff_and_remains_the_terminal_outcome");
    let _serial = serial_case();
    let ctx = Ctx::new("owner-idle-cancel");
    let seed = ctx.seed_fixture_idle(
        "read,init,text,background_start:job-1,result,eofwait",
        POLICY,
    );
    let probe = seed.probe.clone();
    let requested = Rc::new(Cell::new(false));
    let requested_once = requested.clone();
    let script = Rc::new(Script::default()).on(
        OwnerPoint::BeforeIdleCloseCheck,
        super::harness::Act::Pause(Box::new(move |_| {
            if requested_once.replace(true) {
                return;
            }
            let request = CancelRequest {
                binding: probe.binding.clone(),
                reason: "user_requested".into(),
                requested_at: "2026-12-06T00:00:00Z".into(),
            };
            assert!(matches!(
                probe
                    .store()
                    .request_cancel(&request, super::harness::deadline()),
                Ok(hf_domain::task_lifecycle::CancelRequestOutcome::Requested(
                    _
                ))
            ));
        })),
    );
    let idle_close_seen = Arc::new(AtomicBool::new(false));
    let observed_idle_close = idle_close_seen.clone();
    let writer = WriterConfig {
        writer: Some(Arc::new(
            move |point, runtime: &mut crate::task_runtime::writer_service::Runtime| {
                if point == seams::WriterPoint::BeforeAckSend && runtime.input_close_cause.is_some()
                {
                    observed_idle_close.store(true, Ordering::Release);
                }
                false
            },
        )),
        ..WriterConfig::default()
    };
    let signals = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = signals.clone();
    let _signal = seams::install_cancel_signal(Rc::new(move |_, signal| {
        seen.borrow_mut().push(signal);
        None
    }));
    let case = start_owner_fixture_idle(&ctx, &seed, &writer, &script, POLICY);
    let (outcome, reply) = with_case(&ctx, case, drive_bounded);
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(matches!(reply, Some(Ok(Reply::Started(task))) if task == seed.binding.task.as_str()));
    assert_eq!(
        signals.borrow().as_slice(),
        [hf_platform::process::OwnedSignal::Terminate]
    );
    assert_eq!(script.arrivals(OwnerPoint::BeforeIdleCloseCheck), 1);
    assert!(!idle_close_seen.load(Ordering::Acquire));
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
    let evidence = seed.evidence();
    assert_eq!(evidence.binding, seed.binding);
    assert_eq!(
        evidence.ownership.request.generation,
        seed.binding.generation
    );
    assert!(evidence.cancel.is_some());
    let observation = evidence.observation;
    assert!(observation.input_closed && observation.drained);
    assert_eq!(observation.obligations, Completeness::Unknown);
    assert!(observation.result.is_none() && observation.obligation_witness.is_none());
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn fixture_idle_codec_rejects_mismatched_policy_and_production_v2_bytes() {
    isolated("fixture_idle_codec_rejects_mismatched_policy_and_production_v2_bytes");
    let _serial = serial_case();
    let ctx = Ctx::new("owner-idle-codec-negative");
    let seed = ctx.seed(
        "read,init,text,result,exit:0",
        hf_backends::backend_launch::CLAUDE_VERSION,
    );
    let encoded =
        hf_interfaces::task_runtime::encode_fixture_idle_invitation(&seed.invitation, POLICY)
            .unwrap();
    let different_policy = FixtureIdlePolicy {
        idle_millis: POLICY.idle_millis + 1,
        ..POLICY
    };
    assert!(
        hf_interfaces::task_runtime::decode_fixture_idle_invitation(&encoded, different_policy)
            .is_err()
    );
    let wrong_requirement = FixtureIdlePolicy {
        requirement: FixtureRequirement::Incidental,
        ..POLICY
    };
    assert!(
        hf_interfaces::task_runtime::decode_fixture_idle_invitation(&encoded, wrong_requirement)
            .is_err()
    );
    let mut production_v2 = encoded;
    assert!(hf_interfaces::task_runtime::decode_invitation(&production_v2).is_err());
    production_v2[..5].copy_from_slice(b"HFTI\x02");
    assert!(
        hf_interfaces::task_runtime::decode_fixture_idle_invitation(&production_v2, POLICY)
            .is_err()
    );
    for idle_millis in [0, 21_600_001] {
        let invalid = FixtureIdlePolicy {
            idle_millis,
            ..POLICY
        };
        assert!(hf_interfaces::task_runtime::fixture_idle_configuration(invalid).is_err());
    }
}
