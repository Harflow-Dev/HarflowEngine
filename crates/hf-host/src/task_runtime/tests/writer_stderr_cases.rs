//! Ordinary writer settlement from acknowledged stderr capture.
use super::{
    driver::{Driver, init_line, result_line},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
};
use hf_domain::task_lifecycle::CancelRequest;
use hf_domain::{process::ProcessExit, task_runtime::CaptureLoss};

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn quota_stderr_overrides_successful_result_only_after_clean_capture() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_stderr_cases::quota_stderr_overrides_successful_result_only_after_clean_capture",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stderr-quota");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let line = b"api_error: insufficient_quota";
    let split = 9;
    driver.capture_stderr(&line[..split]);
    driver.capture_stderr(&line[split..]);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );

    let evidence = seed.evidence();
    assert!(
        evidence
            .observation
            .result
            .as_ref()
            .is_some_and(|r| r.success)
    );
    assert_eq!(status(&seed).as_deref(), Some("failed"));
    let projection = seed.status_text().expect("stored terminal status");
    assert!(projection.contains("\"failure_diagnostic\":{\"category\":\"usage_limit\""));
    assert!(projection.contains("\"source\":\"stderr\""));
    assert!(projection.contains(hf_domain::usage_limit::USAGE_LIMIT_REASON));
    assert!(!projection.contains("\"excerpt\""));
    let events = seed
        .store()
        .event_read(
            &hf_domain::event_read::EventQuery {
                task: seed.binding.task.clone(),
                limit: 200,
                filter: hf_domain::event_read::EventFilter::All,
                from_oldest: true,
                cursor: None,
            },
            super::harness::deadline(),
        )
        .unwrap();
    let finished = events
        .events
        .iter()
        .find(|event| event.kind.as_deref() == Some("task_finished"))
        .expect("task_finished projection");
    let body = String::from_utf8(finished.body.clone()).unwrap();
    assert!(body.contains("\"kind\":\"task_finished\""));
    assert!(body.contains("\"status\":\"failed\""));
    assert!(!body.contains("\"failure_diagnostic\""));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn unsupported_or_oversized_stderr_keeps_legacy_completion() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_stderr_cases::unsupported_or_oversized_stderr_keeps_legacy_completion",
    );
    let _serial = serial_case();
    for (name, stderr) in [
        ("stderr-auth", &b"Error: 401 rate_limit_error"[..]),
        ("stderr-outage", &b"Error: 503 usage_limit_reached"[..]),
    ] {
        let (ctx, seed) = seeded(name);
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        driver.capture(&[init_line(), result_line("\"done\"")].concat());
        driver.capture_stderr(stderr);
        assert!(
            driver
                .finish(ProcessExit::Code(0), CaptureLoss::None)
                .terminal
        );
        assert_eq!(status(&seed).as_deref(), Some("completed"), "{name}");
        let projection = seed.status_text().unwrap();
        assert!(!projection.contains("\"failure_diagnostic\":{"), "{name}");
        seed.assert_never_accepted();
    }

    let (ctx, seed) = seeded("stderr-oversized");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let mut oversized = vec![b'x'; hf_interfaces::task_runtime::STDERR_LINE_LIMIT + 1];
    oversized.extend_from_slice(b" api_error: insufficient_quota\n");
    for chunk in oversized.chunks(4_096) {
        driver.capture_stderr(chunk);
    }
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    let projection = seed.status_text().unwrap();
    assert!(!projection.contains("\"failure_diagnostic\":{"));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn loss_first_attested_at_finish_keeps_legacy_completion() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_stderr_cases::loss_first_attested_at_finish_keeps_legacy_completion",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stderr-finish-loss");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture_stderr(b"api_error: insufficient_quota");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::Stall)
            .terminal
    );
    let evidence = seed.evidence();
    assert!(evidence.observation.capture_known_loss && evidence.observation.observation_gap);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    let projection = seed.status_text().unwrap();
    assert!(!projection.contains("\"failure_diagnostic\":{"));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn adopted_cancel_precedes_stderr_quota_diagnostic() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::writer_stderr_cases::adopted_cancel_precedes_stderr_quota_diagnostic",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stderr-cancel");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture_stderr(b"api_error: insufficient_quota");
    let request = CancelRequest {
        binding: seed.binding.clone(),
        reason: "user_requested".into(),
        requested_at: "2026-11-20T10:01:00Z".into(),
    };
    assert!(matches!(
        seed.store()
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
    assert_eq!(status(&seed).as_deref(), Some("cancelled"));
    let evidence = seed.evidence();
    assert_eq!(
        evidence.cancel.as_ref().map(|intent| intent.sequence),
        Some(1)
    );
    assert_ne!(
        evidence.ownership.phase,
        hf_domain::ownership::Phase::AcceptanceRecorded
    );
    let projection = seed.status_text().unwrap();
    assert!(!projection.contains("\"failure_diagnostic\":{"));
}
