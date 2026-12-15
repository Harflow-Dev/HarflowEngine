//! Selective stop transport through the original-owner fixture.
use super::{
    harness::{
        Act, Ctx, Outcome, Script, WriterConfig, start_owner, start_owner_fixture_idle, with_case,
    },
    serial_case,
};
use crate::task_runtime::seams::{self, OwnerPoint};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    owner_policy::Requirement as FixtureRequirement,
    ownership::{Digest, Id},
    process::ProcessExit,
    task_lifecycle::ResultWitness,
    task_lifecycle::{
        CancelRequest, CancelRequestOutcome, Completeness, Requirement as StoredRequirement,
    },
    task_runtime::FixtureIdlePolicy,
    task_runtime::IdleCandidate,
};
use std::{
    cell::Cell,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

fn isolated(name: &str) {
    super::cancel_subprocess::require_case(&format!(
        "task_runtime::tests::owner_idle_selective_stop_cases::{name}"
    ));
}

const POLICY: FixtureIdlePolicy = FixtureIdlePolicy {
    requirement: FixtureRequirement::Incidental,
    idle_millis: 40,
};

#[test]
fn production_declaration_digest_matches_independent_sha256_adapter() {
    use hf_domain::task_runtime::BackgroundRequirement::{Incidental, Required};
    use hf_interfaces::task_runtime::{
        INCIDENTAL_IDLE_MILLIS, declaration_configuration, declaration_configuration_digest,
    };
    let digest = hf_storage::Sha256Digest;
    for (requirement, expected) in [
        (
            Required,
            "5dbd999d8a22362a5847fc8265ae44d3e91e14733950a0627fd7dec8b2960c1b",
        ),
        (
            Incidental,
            "c1853a8fc93644d4205ebaf32d42c3dfebd67d9ea1ea940a52140b0326101c1b",
        ),
    ] {
        let configuration = declaration_configuration(requirement);
        assert_eq!(
            digest.digest_parts(&[&configuration]),
            Digest::new(expected.into()).unwrap()
        );
        assert_eq!(
            declaration_configuration_digest(requirement),
            Digest::new(expected.into()).unwrap()
        );
    }
    assert_eq!(INCIDENTAL_IDLE_MILLIS, 600_000);
}

#[test]
fn production_stop_selection_requires_exactly_one_open_task() {
    let result = ResultWitness {
        turn: Id::new("00000000000000000000000000000006".into()).unwrap(),
        digest: Digest::new("a".repeat(64)).unwrap(),
        source_end: 9,
        success: true,
    };
    let candidate = |open_tasks| IdleCandidate {
        stdout_end: 9,
        stderr_end: 0,
        result: result.clone(),
        open_tasks,
    };
    assert!(
        crate::task_runtime::owner_stop::select_stop_target(&candidate(vec![]))
            .unwrap()
            .is_none()
    );
    assert!(
        crate::task_runtime::owner_stop::select_stop_target(&candidate(vec![
            "a".into(),
            "b".into()
        ]))
        .unwrap()
        .is_none()
    );
    let selected =
        crate::task_runtime::owner_stop::select_stop_target(&candidate(vec!["only".into()]))
            .unwrap()
            .unwrap();
    assert_eq!(selected.0, "only");
    assert_eq!(selected.1.len(), 32);
    assert!(selected.1.bytes().all(|byte| byte.is_ascii_hexdigit()));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn declared_incidental_run_uses_writer_stop_once_and_keeps_original_success() {
    isolated("declared_incidental_run_uses_writer_stop_once_and_keeps_original_success");
    let _serial = serial_case();
    let ctx = Ctx::new("declared-idle-stop");
    let seed = ctx.seed_declared_incidental("read,init,selective_stop_single,eofwait,exit:0");
    let _elapsed =
        seams::install_quiet_elapsed(Rc::new(|actual| actual + Duration::from_secs(600)));
    let case = start_owner(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &Rc::new(Script::default()),
        None,
    );
    let candidate = hf_domain::task_runtime::IdleCandidate {
        stdout_end: 0,
        stderr_end: 0,
        result: hf_domain::task_lifecycle::ResultWitness {
            turn: hf_domain::ownership::Id::new("00000000000000000000000000000006".into()).unwrap(),
            digest: hf_domain::ownership::Digest::new("a".repeat(64)).unwrap(),
            source_end: 0,
            success: true,
        },
        open_tasks: vec!["task-a".into()],
    };
    let (outcome, reply) = with_case(&ctx, case, |case| {
        case.runtime.initialize().unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if case.runtime.tick().unwrap() {
                assert!(!case.runtime.control_selective_stop(&candidate).unwrap());
                return Outcome::Settled(0);
            }
            assert!(
                Instant::now() < until,
                "declared incidental run did not settle"
            );
            thread::sleep(Duration::from_millis(1));
        }
    });
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(
        super::launch_support::events(&seed)
            .iter()
            .all(|event| event.kind.as_deref() != Some("user_message"))
    );
    assert!(
        matches!(reply, Some(Ok(crate::task_runtime::dispatch_child::Reply::Started(task))) if task == seed.binding.task.as_str())
    );
    let frame = std::fs::read(ctx.fake.gates.join("stop-frame")).unwrap();
    let text = std::str::from_utf8(&frame).unwrap();
    assert!(text.contains("\"task_id\":\"task-a\""));
    let request_id = text
        .split("\"request_id\":\"")
        .nth(1)
        .unwrap()
        .split('\"')
        .next()
        .unwrap();
    assert_eq!(request_id.len(), 32);
    assert!(request_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_qualified_evidence(&seed);

    // A stop attempt is final even if a later pass still sees the task open.
    assert_eq!(frame.iter().filter(|byte| **byte == b'\n').count(), 1);
}

fn drive_bounded(case: &mut super::owner_case::OwnerCase) -> Outcome {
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

fn assert_qualified_evidence(seed: &super::probe::Seed) {
    let evidence = seed.evidence();
    assert_eq!(seed.evidence(), evidence, "qualified shape survives reread");
    let observation = evidence.observation;
    assert!(observation.input_closed && observation.drained);
    assert_eq!(observation.exit, ProcessExit::Code(0));
    assert_eq!(observation.requirement, StoredRequirement::Incidental);
    assert_eq!(observation.obligations, Completeness::Complete);
    let result = observation.result.as_ref().expect("current result");
    assert!(result.success);
    let witness = observation
        .obligation_witness
        .as_ref()
        .expect("settled inventory");
    assert_eq!(witness.turn, result.turn);
    let failed: Vec<_> = witness
        .observed_items
        .iter()
        .filter(|item| item.failed)
        .collect();
    assert_eq!(
        failed.len(),
        1,
        "selected target is the only failed obligation"
    );
    let item_id = |part: &[u8]| {
        let mut encoded = Vec::new();
        for value in [
            b"incidental-item-v1".as_slice(),
            witness.turn.as_str().as_bytes(),
            part,
        ] {
            encoded.extend_from_slice(&(value.len() as u64).to_be_bytes());
            encoded.extend_from_slice(value);
        }
        hf_storage::Sha256Digest.digest_parts(&[&encoded]).as_str()[..32].to_owned()
    };
    assert_eq!(failed[0].id.as_str(), item_id(b"task-a"));
    assert_eq!(seed.task_status().as_deref(), Some("completed"));
    assert!(!seed.status_text().unwrap().contains("\"summary\":\""));
}

fn assert_measured_order(ctx: &Ctx) {
    let (stdout, _) = ctx.fake.emitted();
    let markers: [&[u8]; 6] = [
        b"\"subtype\": \"task_updated\"",
        b"\"status\": \"killed\"",
        b"\"subtype\": \"task_notification\"",
        b"\"status\": \"stopped\"",
        b"\"type\": \"control_response\"",
        b"\"status\": \"completed\"",
    ];
    let positions: Vec<usize> = markers
        .iter()
        .map(|marker| {
            stdout
                .windows(marker.len())
                .position(|window| window == *marker)
                .unwrap()
        })
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    let followup = stdout
        .windows(b"\"id\": \"m9\"".len())
        .position(|window| window == b"\"id\": \"m9\"")
        .unwrap();
    let final_result = stdout
        .windows(b"\"type\": \"result\"".len())
        .rposition(|window| window == b"\"type\": \"result\"")
        .unwrap();
    assert!(positions[5] < followup && followup < final_result);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn owner_idle_selective_stop_writes_once_and_preserves_only_the_measured_order() {
    isolated("owner_idle_selective_stop_writes_once_and_preserves_only_the_measured_order");
    let _serial = serial_case();
    let ctx = Ctx::new("owner-idle-selective-stop");
    let seed = ctx.seed_fixture_idle("read,init,selective_stop,eofwait,exit:0", POLICY);
    let case = start_owner_fixture_idle(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &Rc::new(Script::default()),
        POLICY,
    );
    let _target = seams::install_selective_stop_target("task-a".into(), "c".repeat(32));
    let (outcome, reply) = with_case(&ctx, case, drive_bounded);
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(
        matches!(reply, Some(Ok(crate::task_runtime::dispatch_child::Reply::Started(task))) if task == seed.binding.task.as_str())
    );
    assert_eq!(ctx.fake.starts(), 1);

    let request = format!(
        "{{\"type\":\"control_request\",\"request_id\":\"{}\",\"request\":{{\"subtype\":\"stop_task\",\"task_id\":\"task-a\"}}}}\n",
        "c".repeat(32),
    );
    assert_eq!(
        std::fs::read(ctx.fake.gates.join("stop-frame")).unwrap(),
        request.as_bytes(),
        "fake accepted exactly one complete stop frame",
    );

    assert_qualified_evidence(&seed);
    assert_measured_order(&ctx);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pending_cancel_after_child_exit_forces_conservative_terminal_fallback() {
    isolated("pending_cancel_after_child_exit_forces_conservative_terminal_fallback");
    let _serial = serial_case();
    let ctx = Ctx::new("ss-cancel");
    let seed = ctx.seed_fixture_idle("read,init,selective_stop,eofwait,exit:0", POLICY);
    let probe = seed.probe.clone();
    let arrivals = Rc::new(Cell::new(0));
    let observed = arrivals.clone();
    let script = Rc::new(Script::default()).on(
        OwnerPoint::AfterFinalScan,
        Act::Pause(Box::new(move |_| {
            observed.set(observed.get() + 1);
            let request = CancelRequest {
                binding: probe.binding.clone(),
                reason: "user_requested".into(),
                requested_at: "2026-12-06T00:00:00Z".into(),
            };
            assert!(matches!(
                probe
                    .store()
                    .request_cancel(&request, super::harness::deadline()),
                Ok(CancelRequestOutcome::Requested(_))
            ));
        })),
    );
    let case = start_owner_fixture_idle(&ctx, &seed, &WriterConfig::default(), &script, POLICY);
    let _target = seams::install_selective_stop_target("task-a".into(), "c".repeat(32));
    let (outcome, reply) = with_case(&ctx, case, drive_bounded);
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(matches!(
        reply,
        Some(Ok(crate::task_runtime::dispatch_child::Reply::Started(_)))
    ));
    assert_eq!(
        arrivals.get(),
        1,
        "the request is inserted after final scan and before terminal publication"
    );
    assert_eq!(ctx.fake.starts(), 1);

    let evidence = seed.evidence();
    assert_eq!(
        seed.evidence(),
        evidence,
        "fallback lifecycle evidence survives reread"
    );
    assert_eq!(evidence.observation.exit, ProcessExit::Code(0));
    assert!(evidence.observation.input_closed && evidence.observation.drained);
    assert_eq!(evidence.observation.obligations, Completeness::Unknown);
    assert!(evidence.observation.result.is_none());
    assert!(evidence.observation.obligation_witness.is_none());
    assert!(
        evidence.cancel.is_none(),
        "an unadopted request does not become cancellation"
    );
    assert!(
        seed.probe
            .store()
            .pending_cancel_request(&seed.binding, super::harness::deadline())
            .unwrap()
    );
    assert_eq!(seed.task_status().as_deref(), Some("failed"));

    let events = seed
        .probe
        .store()
        .event_read(
            &hf_domain::event_read::EventQuery {
                task: seed.binding.task.clone(),
                limit: 10,
                filter: hf_domain::event_read::EventFilter::Kinds(vec!["task_finished".into()]),
                from_oldest: true,
                cursor: None,
            },
            super::harness::deadline(),
        )
        .unwrap();
    assert_eq!(events.events.len(), 1);
    assert_eq!(events.events[0].kind.as_deref(), Some("task_finished"));
}
