//! Natural post-stdin-close background settlement from the captured protocol order.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::{
    harness::{
        Ctx, Outcome, Script, WriterConfig, start_owner, start_owner_fixture_idle, with_case,
    },
    serial_case,
};
use crate::task_runtime::{seams::WriterPoint, writer_service::Runtime as WriterRuntime};
use hf_domain::{
    event_read::{EventFilter, EventQuery},
    process::ProcessExit,
    task_lifecycle::{Completeness, Requirement as StoredRequirement},
    task_runtime::{FixtureIdlePolicy, InputCloseCause},
};
use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn isolated(name: &str) {
    super::cancel_subprocess::require_case(&format!(
        "task_runtime::tests::owner_eof_replay::{name}"
    ));
}

const POLICY: FixtureIdlePolicy = FixtureIdlePolicy {
    requirement: hf_domain::owner_policy::Requirement::Required,
    idle_millis: 40,
};

fn drive_replay(case: &mut super::harness::OwnerCase, ctx: &Ctx, released: &AtomicBool) -> Outcome {
    case.runtime.initialize().unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    let mut gate_open = false;
    loop {
        let done = case.runtime.tick().unwrap();
        if released.load(Ordering::Acquire) && !gate_open {
            assert!(case.runtime.input_closed);
            ctx.cleanup.gates.borrow_mut().open("a");
            gate_open = true;
        }
        if done {
            assert!(
                gate_open,
                "the fake exited before the clean result was admitted"
            );
            return Outcome::Settled(0);
        }
        assert!(
            Instant::now() < end,
            "owner replay did not settle within its bound"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn declared_incidental_natural_background_completion_publishes_success() {
    isolated("declared_incidental_natural_background_completion_publishes_success");
    let _serial = serial_case();
    let ctx = Ctx::new("natural-incidental");
    let seed = ctx.seed_declared_incidental("read,init,background_natural,eofwait,exit:0");
    let case = start_owner(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &Rc::new(Script::default()),
        None,
    );
    let (outcome, reply) = with_case(&ctx, case, |case| {
        case.runtime.initialize().unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            if case.runtime.tick().unwrap() {
                return Outcome::Settled(0);
            }
            assert!(
                Instant::now() < end,
                "natural background run did not settle"
            );
            thread::sleep(Duration::from_millis(1));
        }
    });
    assert_eq!(outcome, Outcome::Settled(0));
    assert!(
        matches!(reply, Some(Ok(crate::task_runtime::dispatch_child::Reply::Started(task))) if task == seed.binding.task.as_str())
    );
    assert!(!ctx.fake.gates.join("stop-frame").exists());

    let observation = seed.evidence().observation;
    assert!(observation.input_closed && observation.drained);
    assert_eq!(observation.exit, ProcessExit::Code(0));
    assert_eq!(observation.requirement, StoredRequirement::Incidental);
    assert_eq!(observation.obligations, Completeness::Complete);
    assert!(
        observation
            .result
            .as_ref()
            .is_some_and(|result| result.success)
    );
    let witness = observation
        .obligation_witness
        .as_ref()
        .expect("natural inventory");
    assert_eq!(witness.observed_items.len(), 1);
    assert!(!witness.observed_items[0].failed);
    let status = seed.status_text().unwrap();
    assert!(status.contains("\"status\":\"completed\""), "{status}");
    assert!(status.contains("natural settled"), "{status}");
}

fn assert_order(stdout: &[u8]) {
    let frames: [&[u8]; 14] = [
        b"\"subtype\": \"init\"",
        b"\"type\": \"assistant\"",
        b"\"type\": \"rate_limit_event\"",
        b"\"subtype\": \"background_tasks_changed\"",
        b"\"subtype\": \"task_started\"",
        b"\"type\": \"user\"",
        b"first response",
        b"\"type\": \"result\"",
        b"\"subtype\": \"task_updated\"",
        b"\"subtype\": \"task_notification\"",
        b"\"subtype\": \"background_tasks_changed\"",
        b"\"subtype\": \"init\"",
        b"settled response",
        b"\"result\": \"settled\"",
    ];
    let mut offset = 0;
    for frame in frames {
        let relative = stdout[offset..]
            .windows(frame.len())
            .position(|window| window == frame)
            .expect("expected protocol frame in captured output order");
        offset += relative + frame.len();
    }
    assert_eq!(
        stdout
            .windows(b"\"type\": \"result\"".len())
            .filter(|window| *window == b"\"type\": \"result\"")
            .count(),
        2
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn owner_reopens_and_drains_background_followup_after_idle_stdin_close() {
    isolated("owner_reopens_and_drains_background_followup_after_idle_stdin_close");
    let _serial = serial_case();
    let ctx = Ctx::new("eof-r");
    let seed = ctx.seed_fixture_idle("read,background_replay,exit:0", POLICY);
    let accepted = Arc::new(AtomicBool::new(false));
    let accepted_by_writer = accepted.clone();
    let accepted_end = Arc::new(AtomicU64::new(0));
    let accepted_end_by_writer = accepted_end.clone();
    let writer = WriterConfig {
        writer: Some(Arc::new(move |point, runtime: &mut WriterRuntime| {
            if point == WriterPoint::BeforeAckSend
                && !runtime.stream.malformed()
                && runtime.input_close_cause == Some(InputCloseCause::IdleCutoff)
                && let Some((witness, _)) = runtime
                    .stream
                    .claude()
                    .and_then(|s| s.provisional_result_for_test())
            {
                accepted_end_by_writer.store(witness.source_end, Ordering::Release);
                accepted_by_writer.store(true, Ordering::Release);
            }
            false
        })),
        ..WriterConfig::default()
    };
    let case = start_owner_fixture_idle(&ctx, &seed, &writer, &Rc::new(Script::default()), POLICY);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_replay(case, &ctx, &accepted));

    assert_eq!(outcome, Outcome::Settled(0));
    assert!(
        matches!(reply, Some(Ok(crate::task_runtime::dispatch_child::Reply::Started(task))) if task == seed.binding.task.as_str())
    );
    assert!(accepted.load(Ordering::Acquire));
    assert_eq!(ctx.fake.starts(), 1);

    let evidence = seed.evidence();
    let observation = evidence.observation;
    let (stdout, stderr) = ctx.fake.emitted();
    assert_order(&stdout);
    assert_eq!(observation.stdout_end, stdout.len() as u64);
    assert_eq!(accepted_end.load(Ordering::Acquire), stdout.len() as u64);
    assert_eq!(observation.stderr_end, stderr.len() as u64);
    assert!(observation.input_closed && observation.drained);
    assert!(!observation.capture_known_loss);
    assert!(!observation.observation_gap);
    assert_eq!(observation.requirement, StoredRequirement::Incidental);
    assert_eq!(observation.obligations, Completeness::Unknown);
    assert_eq!(observation.exit, ProcessExit::Code(0));
    assert!(observation.result.is_none() && observation.obligation_witness.is_none());
    assert_eq!(seed.task_status().as_deref(), Some("failed"));
    assert!(!seed.status_text().unwrap().contains("\"summary\":\""));

    let events = seed
        .store()
        .event_read(
            &EventQuery {
                task: seed.binding.task.clone(),
                limit: 200,
                filter: EventFilter::All,
                from_oldest: true,
                cursor: None,
            },
            super::harness::deadline(),
        )
        .unwrap();
    assert_eq!(
        events
            .events
            .iter()
            .filter(|event| event.kind.as_deref() == Some("task_started"))
            .count(),
        1
    );
}
