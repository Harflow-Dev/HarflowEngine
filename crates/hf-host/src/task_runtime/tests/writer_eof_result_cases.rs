//! Exact stdout EOF result settlement through the writer and durable store.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line},
    harness::{Ctx, Seed, WriterConfig, deadline},
    serial_case,
    writer_cases::{seeded, status},
};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    event_read::{EventFilter, EventQuery},
    process::ProcessExit,
    task_lifecycle::CancelRequest,
    task_runtime::CaptureLoss,
};

fn fixture(path: &str, original_session: &str, remove_lf: bool) -> Vec<u8> {
    let original = std::fs::read(format!(
        "{}/../hf-interfaces/tests/fixtures/{path}/stdout.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let expected = if remove_lf {
        "4054430506d1a9de5724661516bc2a88b1346bf692870c225561d40142dfd481"
    } else {
        "b9c1b45c6aaab950b3ec1076608645e47a1684acecd0aa04707f01615ff4d5ca"
    };
    assert_eq!(
        hf_storage::Sha256Digest.digest_parts(&[&original]).as_str(),
        expected
    );
    let mut bytes = String::from_utf8(original)
        .unwrap()
        .replace(
            &format!("\"{original_session}\""),
            &format!("\"{SESSION}\""),
        )
        .into_bytes();
    if remove_lf {
        assert_eq!(bytes.pop(), Some(b'\n'));
    }
    assert!(!bytes.ends_with(b"\n"));
    bytes
}

fn replay_seed(remove_lf: bool) -> (Ctx, Seed) {
    if remove_lf {
        let ctx = Ctx::new("eof-result-long-prompt");
        let seed = ctx.seed_prompt(
            "read",
            hf_backends::backend_launch::CLAUDE_VERSION,
            &"🦀".repeat(2001),
        );
        (ctx, seed)
    } else {
        seeded("eof-result")
    }
}

fn replay(path: &str, session: &str, remove_lf: bool) {
    let bytes = fixture(path, session, remove_lf);
    let start = bytes.iter().rposition(|&b| b == b'\n').unwrap() + 1;
    let (ctx, seed) = replay_seed(remove_lf);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    assert_eq!(
        seed.evidence().observation.event_projection_truncated,
        remove_lf
    );
    driver.capture(&bytes[..start]);
    let middle = start + (bytes.len() - start) / 2;
    driver.capture(&bytes[start..middle]);
    driver.capture(&bytes[middle..]);
    let before = seed.evidence();
    assert!(before.observation.result.is_none());
    assert_eq!(before.observation.stdout_end, bytes.len() as u64);
    assert_eq!(std::fs::read(driver.raw_file("stdout.raw")).unwrap(), bytes);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let after = seed.evidence();
    assert_eq!(after.revision, before.revision + 1);
    let witness = after.observation.result.as_ref().unwrap();
    assert!(witness.success);
    assert_eq!(witness.turn, seed.binding.attempt);
    assert_eq!(witness.source_end, bytes.len() as u64);
    assert_eq!(
        witness.digest,
        hf_storage::Sha256Digest.digest_parts(&[&bytes[start..]])
    );
    assert_eq!(std::fs::read(driver.raw_file("stdout.raw")).unwrap(), bytes);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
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
            deadline(),
        )
        .unwrap()
        .events;
    let usage: Vec<_> = events
        .iter()
        .filter(|e| e.kind.as_deref() == Some("usage"))
        .collect();
    assert_eq!(usage.len(), 1);
    let usage = usage[0];
    let body = std::str::from_utf8(&usage.body).unwrap();
    assert!(body.contains(&format!("\"raw_offset\":{start}")), "{body}");
    let finished = events
        .iter()
        .find(|e| e.kind.as_deref() == Some("task_finished"))
        .unwrap();
    assert_eq!(finished.seq, usage.seq.and_then(|seq| seq.checked_add(1)));
    assert_eq!(
        after.observation.normalized_event_bytes,
        before.observation.normalized_event_bytes
            + usage.body.len() as u64
            + 1
            + finished.body.len() as u64
            + 1
    );
    let summary = if remove_lf { "OK" } else { "done" };
    assert!(
        seed.status_text()
            .unwrap()
            .contains(&format!("\"summary\":\"{summary}\""))
    );
    if remove_lf {
        assert!(after.observation.event_projection_truncated);
        assert!(body.contains("\"truncated\":true"));
    }
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pinned_success_and_recorded_r01_publish_at_eof() {
    require_case(
        "task_runtime::tests::writer_eof_result_cases::pinned_success_and_recorded_r01_publish_at_eof",
    );
    let _serial = serial_case();
    replay("claude_stream_synthetic/unterminated_result", "s1", false);
    replay(
        "claude_fake_r01_oneshot",
        "00000000-0000-4000-8000-000000000001",
        true,
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn stderr_quota_and_unadopted_cancel_at_result_eof() {
    require_case(
        "task_runtime::tests::writer_eof_result_cases::stderr_quota_and_unadopted_cancel_at_result_eof",
    );
    let _serial = serial_case();
    for quota in [false, true] {
        let (ctx, seed) = seeded("eof-result-cancel-quota");
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        let result = result_line("\"done\"");
        driver.capture(&init_line());
        driver.capture(&result[..result.len() - 1]);
        if quota {
            driver.capture_stderr(b"api_error: insufficient_quota");
        } else {
            let request = CancelRequest {
                binding: seed.binding.clone(),
                reason: "user_requested".into(),
                requested_at: "2026-11-20T10:01:00Z".into(),
            };
            assert!(matches!(
                seed.store().request_cancel(&request, deadline()).unwrap(),
                hf_domain::task_lifecycle::CancelRequestOutcome::Requested(_)
            ));
        }
        assert!(
            driver
                .finish(ProcessExit::Code(0), CaptureLoss::None)
                .terminal
        );
        let evidence = seed.evidence();
        if quota {
            assert_eq!(status(&seed).as_deref(), Some("failed"));
            assert!(
                !seed
                    .status_text()
                    .unwrap()
                    .contains("\"source\":\"stderr\"")
            );
            assert!(evidence.observation.result.is_none());
            assert!(evidence.observation.observation_gap);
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
                    deadline(),
                )
                .unwrap()
                .events;
            assert!(!events.iter().any(|e| e.kind.as_deref() == Some("usage")));
        } else {
            assert_eq!(status(&seed).as_deref(), Some("completed"));
            assert!(evidence.cancel.is_none());
            assert!(evidence.observation.result.as_ref().unwrap().success);
        }
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn nested_usage_truncation_keeps_clean_eof_result() {
    require_case(
        "task_runtime::tests::writer_eof_result_cases::nested_usage_truncation_keeps_clean_eof_result",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("eof-result-truncated-usage");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    let result = format!(
        r#"{{"type":"result","session_id":"{SESSION}","subtype":"success","is_error":false,"result":"done","usage":{{"input_tokens":3,"output_tokens":4,"nested":[[[[[["value"]]]]]]}}}}"#
    );
    driver.capture(result.as_bytes());
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let observation = seed.evidence().observation;
    assert!(observation.result.as_ref().unwrap().success);
    assert!(observation.event_projection_truncated);
    assert!(!observation.observation_gap && !observation.capture_known_loss);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn adopted_cancel_refuses_unterminated_success() {
    require_case(
        "task_runtime::tests::writer_eof_result_cases::adopted_cancel_refuses_unterminated_success",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("eof-result-adopted-cancel");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    let result = result_line("\"done\"");
    driver.capture(&init_line());
    driver.capture(&result[..result.len() - 1]);
    let request = CancelRequest {
        binding: seed.binding.clone(),
        reason: "user_requested".into(),
        requested_at: "2026-11-20T10:01:00Z".into(),
    };
    assert!(matches!(
        seed.store().request_cancel(&request, deadline()).unwrap(),
        hf_domain::task_lifecycle::CancelRequestOutcome::Requested(_)
    ));
    let ack = driver.command_with_outcome(
        hf_domain::task_runtime::WriterOperation::PollCancel,
        hf_domain::task_runtime::WriterOutcome::Adopted,
    );
    assert_eq!(ack.outcome, hf_domain::task_runtime::WriterOutcome::Adopted);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let evidence = seed.evidence();
    assert!(evidence.cancel.is_some());
    assert!(evidence.observation.result.is_none());
    assert!(evidence.observation.observation_gap);
    assert_eq!(status(&seed).as_deref(), Some("cancelled"));
    assert!(!seed.status_text().unwrap().contains("\"summary\":\"done\""));
}

fn append_stale_event(store: &hf_storage::Store, task: &hf_domain::task_read::TaskId) {
    use hf_domain::event_read::{CaptureState, LogFacts};
    // Advance only the independent event log to make the pending usage sequence stale.
    let body = b"{\"kind\":\"notice\"}".to_vec();
    let event = hf_storage::EventAppend {
        seq: 100,
        kind: "notice".into(),
        raw_len: body.len() as u64,
        body,
    };
    store
        .append_event(
            task,
            &event,
            &LogFacts {
                task_status: Some("running".into()),
                available: true,
                capture: CaptureState::Live,
                output_drained: None,
                eof_finished_seq: None,
                within_grace: false,
            },
            deadline(),
        )
        .unwrap();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn eof_store_refusal_poisons_writer_without_fallback_or_ack() {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    require_case(
        "task_runtime::tests::writer_eof_result_cases::eof_store_refusal_poisons_writer_without_fallback_or_ack",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("eof-result-store-refusal");
    let retained = Arc::new(Mutex::new(None));
    let observed = retained.clone();
    let config = WriterConfig {
        retained: Some(Arc::new(move |runtime| {
            let eligible = runtime
                .stream
                .claude()
                .unwrap()
                .peek_eof_result(runtime.stream.claude().unwrap().offset, "test")
                .is_some();
            let poisoned = runtime.entry.writer().is_poisoned();
            *observed.lock().unwrap() = Some((
                poisoned,
                eligible,
                runtime.terminal,
                runtime.stream.summary().is_some(),
            ));
        })),
        ..WriterConfig::default()
    };
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    let result = result_line("\"done\"");
    driver.capture(&init_line());
    driver.capture(&result[..result.len() - 1]);
    let before = seed.evidence();
    append_stale_event(&seed.store(), &seed.binding.task);
    driver.send_finish(ProcessExit::Code(0), CaptureLoss::None);
    super::writer_cases::wait_until("EOF publication refusal", || {
        retained.lock().unwrap().is_some()
    });
    assert_eq!(*retained.lock().unwrap(), Some((true, true, false, false)));
    assert!(
        driver
            .receive_ack_within(Duration::from_millis(200))
            .is_err()
    );
    let after = seed.evidence();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.observation, before.observation);
    assert_eq!(status(&seed).as_deref(), Some("running"));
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
            deadline(),
        )
        .unwrap()
        .events;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.kind.as_deref(), Some("usage" | "task_finished")))
    );
}
