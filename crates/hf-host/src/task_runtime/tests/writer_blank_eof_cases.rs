//! Ordinary writer settlement for blank stdout fragments at attested EOF.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
};
use hf_domain::task_lifecycle::CancelRequest;
use hf_domain::{process::ProcessExit, task_runtime::CaptureLoss};
use std::time::Duration;

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn blank_stdout_eof_preserves_result_and_exact_capture_endpoint() {
    require_case(
        "task_runtime::tests::writer_blank_eof_cases::blank_stdout_eof_preserves_result_and_exact_capture_endpoint",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("blank-eof-pinned");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    let fixture_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../hf-interfaces/tests/fixtures/claude_stream_synthetic/unterminated_whitespace/stdout.jsonl"
    );
    let mut full_fixture = std::fs::read_to_string(fixture_path)
        .unwrap()
        .replace("\"s1\"", &format!("\"{SESSION}\""))
        .into_bytes();
    assert!(full_fixture.ends_with(b"   "));
    let result_end = (full_fixture.len() - 3) as u64;
    let prefix_len = full_fixture.len() - 3;
    let prefix = full_fixture.drain(..prefix_len).collect::<Vec<_>>();
    driver.capture(&prefix);
    let before = seed.evidence().observation;
    assert_eq!(before.result.as_ref().unwrap().source_end, result_end);

    for part in [b" ".as_slice(), b"  ".as_slice()] {
        driver.capture(part);
    }
    let after_tail = seed.evidence().observation;
    assert_eq!(after_tail.result, before.result);
    assert_eq!(
        after_tail.normalized_event_bytes,
        before.normalized_event_bytes
    );
    assert_eq!(after_tail.omitted_events, before.omitted_events);
    assert!(!after_tail.observation_gap);
    let expected_raw = [prefix.as_slice(), b"   "].concat();
    assert_eq!(
        std::fs::read(driver.raw_file("stdout.raw")).unwrap(),
        expected_raw
    );

    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let final_observation = seed.evidence().observation;
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    assert!(!final_observation.observation_gap);
    assert_eq!(
        final_observation.result.as_ref().unwrap().source_end,
        result_end
    );
    assert!(seed.status_text().unwrap().contains("\"summary\":\"done\""));
    assert_eq!(driver.out, result_end + 3);
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn python_whitespace_and_fragmented_unicode_whitespace_are_accepted() {
    require_case(
        "task_runtime::tests::writer_blank_eof_cases::python_whitespace_and_fragmented_unicode_whitespace_are_accepted",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("blank-eof-python-whitespace");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(b"\x1c");
    driver.capture(b" ");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    assert!(!seed.evidence().observation.observation_gap);
    seed.assert_never_accepted();

    let (ctx, unicode) = seeded("blank-eof-unicode-whitespace");
    let mut driver = Driver::start(&ctx, &unicode, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    for part in [&[0xe2][..], &[0x80][..], &[0x83][..]] {
        driver.capture(part);
    }
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&unicode).as_deref(), Some("completed"));
    assert!(!unicode.evidence().observation.observation_gap);
    unicode.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn blank_tails_preserve_each_quota_source() {
    require_case(
        "task_runtime::tests::writer_blank_eof_cases::blank_tails_preserve_each_quota_source",
    );
    let _serial = serial_case();
    let (ctx, quota) = seeded("blank-eof-rate-limit");
    let mut driver = Driver::start(&ctx, &quota, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let quota_line = format!(
        "{{\"type\":\"rate_limit_event\",\"session_id\":\"{SESSION}\",\"rate_limit_info\":{{\"status\":\"rejected\",\"resetsAt\":1760000000}}}}\n"
    );
    driver.capture(quota_line.as_bytes());
    let before_tail = quota.evidence().observation;
    driver.capture(b"   ");
    let after_tail = quota.evidence().observation;
    assert_eq!(after_tail.result, before_tail.result);
    assert_eq!(
        after_tail.normalized_event_bytes,
        before_tail.normalized_event_bytes
    );
    assert_eq!(after_tail.omitted_events, before_tail.omitted_events);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&quota).as_deref(), Some("failed"));
    assert!(
        quota
            .status_text()
            .unwrap()
            .contains("\"source\":\"stream:rate_limit_event\"")
    );
    assert!(!quota.evidence().observation.observation_gap);
    quota.assert_never_accepted();

    let (ctx, stream_error) = seeded("blank-eof-stream-error");
    let mut driver = Driver::start(&ctx, &stream_error, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let error = format!(
        "{{\"type\":\"error\",\"session_id\":\"{SESSION}\",\"error\":{{\"type\":\"rate_limit_error\",\"status\":429}}}}\n"
    );
    driver.capture(error.as_bytes());
    driver.capture(b"   ");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&stream_error).as_deref(), Some("failed"));
    assert!(
        stream_error
            .status_text()
            .unwrap()
            .contains("\"source\":\"stream:error\"")
    );
    assert!(!stream_error.evidence().observation.observation_gap);
    stream_error.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn blank_tail_preserves_stderr_quota_source() {
    require_case(
        "task_runtime::tests::writer_blank_eof_cases::blank_tail_preserves_stderr_quota_source",
    );
    let _serial = serial_case();
    let (ctx, stderr) = seeded("blank-eof-stderr-quota");
    let mut driver = Driver::start(&ctx, &stderr, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture_stderr(b"api_error: insufficient_quota");
    let before_tail = stderr.evidence().observation;
    driver.capture(b"   ");
    let after_tail = stderr.evidence().observation;
    assert_eq!(after_tail.result, before_tail.result);
    assert_eq!(
        after_tail.normalized_event_bytes,
        before_tail.normalized_event_bytes
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&stderr).as_deref(), Some("failed"));
    assert!(
        stderr
            .status_text()
            .unwrap()
            .contains("\"source\":\"stderr\"")
    );
    assert!(!stderr.evidence().observation.observation_gap);
    stderr.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn unqualified_blank_tails_preserve_legacy_gap_and_loss_behavior() {
    require_case(
        "task_runtime::tests::writer_blank_eof_cases::unqualified_blank_tails_preserve_legacy_gap_and_loss_behavior",
    );
    let _serial = serial_case();
    let (ctx, bad_utf8) = seeded("blank-eof-truncated-utf8");
    let mut driver = Driver::start(&ctx, &bad_utf8, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(&[0xe2, 0x80]);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&bad_utf8).as_deref(), Some("completed"));
    assert!(bad_utf8.evidence().observation.observation_gap);
    bad_utf8.assert_never_accepted();

    let (ctx, loss) = seeded("blank-eof-known-loss");
    let mut driver = Driver::start(&ctx, &loss, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(b"   ");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::Stall)
            .terminal
    );
    assert_eq!(status(&loss).as_deref(), Some("completed"));
    assert!(loss.evidence().observation.capture_known_loss);
    assert!(loss.evidence().observation.observation_gap);
    loss.assert_never_accepted();

    let (ctx, prior_gap) = seeded("blank-eof-prior-gap");
    let mut driver = Driver::start(&ctx, &prior_gap, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(b"malformed line\n");
    driver.capture(b"   ");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert!(prior_gap.evidence().observation.observation_gap);
    assert_eq!(status(&prior_gap).as_deref(), Some("completed"));
    prior_gap.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn adopted_cancel_and_mismatched_proof_refuse_blank_tail_finalization() {
    require_case(
        "task_runtime::tests::writer_blank_eof_cases::adopted_cancel_and_mismatched_proof_refuse_blank_tail_finalization",
    );
    let _serial = serial_case();
    let (ctx, adopted) = seeded("blank-eof-adopted-cancel");
    let mut driver = Driver::start(&ctx, &adopted, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(b"   ");
    let request = CancelRequest {
        binding: adopted.binding.clone(),
        reason: "user_requested".into(),
        requested_at: "2026-11-20T10:01:00Z".into(),
    };
    assert!(matches!(
        adopted
            .store()
            .request_cancel(&request, super::harness::deadline())
            .unwrap(),
        hf_domain::task_lifecycle::CancelRequestOutcome::Requested(_)
    ));
    assert_eq!(
        driver
            .command_with_outcome(
                hf_domain::task_runtime::WriterOperation::PollCancel,
                hf_domain::task_runtime::WriterOutcome::Adopted,
            )
            .outcome,
        hf_domain::task_runtime::WriterOutcome::Adopted
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&adopted).as_deref(), Some("cancelled"));
    assert!(adopted.evidence().observation.observation_gap);
    assert!(
        !adopted
            .status_text()
            .unwrap()
            .contains("\"summary\":\"done\"")
    );
    assert_eq!(
        adopted
            .evidence()
            .cancel
            .as_ref()
            .map(|cancel| cancel.sequence),
        Some(1)
    );

    let (ctx, mismatch) = seeded("blank-eof-proof-mismatch");
    let mut driver = Driver::start(&ctx, &mismatch, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(b"   ");
    let wrong_end = driver.out - 1;
    driver.send_finish_with_stdout_end(ProcessExit::Code(0), CaptureLoss::None, wrong_end);
    assert!(
        driver
            .receive_ack_within(Duration::from_millis(250))
            .is_err()
    );
    assert_eq!(status(&mismatch).as_deref(), Some("running"));
    assert!(!mismatch.evidence().observation.observation_gap);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn mismatched_stderr_proof_refuses_blank_tail_finalization() {
    require_case(
        "task_runtime::tests::writer_blank_eof_cases::mismatched_stderr_proof_refuses_blank_tail_finalization",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("blank-eof-stderr-proof-mismatch");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(b"   ");
    let wrong_end = driver.err + 1;
    driver.send_finish_with_stderr_end(ProcessExit::Code(0), CaptureLoss::None, wrong_end);
    assert!(
        driver
            .receive_ack_within(Duration::from_millis(250))
            .is_err()
    );
    assert_eq!(status(&seed).as_deref(), Some("running"));
    assert!(!seed.evidence().observation.observation_gap);
}
