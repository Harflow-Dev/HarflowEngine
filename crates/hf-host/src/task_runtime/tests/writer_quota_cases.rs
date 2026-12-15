//! Ordinary writer settlement for structured quota records on both output pipes.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line},
    flush::{Arm, ArmedFlush},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
};
use hf_domain::{process::ProcessExit, task_runtime::CaptureLoss};
use hf_storage::WalMaintenance;
use std::sync::{Arc, Mutex};

fn rate_limit(reset: &str, session: &str, parent: Option<&str>) -> Vec<u8> {
    rate_limit_status(reset, session, parent, "rejected")
}

fn rate_limit_status(reset: &str, session: &str, parent: Option<&str>, status: &str) -> Vec<u8> {
    let parent = parent.map_or(String::new(), |value| {
        format!(",\"parent_tool_use_id\":\"{value}\"")
    });
    format!(
        "{{\"type\":\"rate_limit_event\",\"session_id\":\"{session}\"{parent},\"rate_limit_info\":{{\"status\":\"{status}\",\"resetsAt\":{reset}}}}}\n"
    )
    .into_bytes()
}

fn complete_with_stdout_quota(
    name: &str,
    reset: &str,
) -> (super::harness::Ctx, super::harness::Seed) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let before = seed.evidence().observation;
    let line = rate_limit(reset, SESSION, None);
    for fragment in line.chunks(11) {
        driver.capture(fragment);
    }
    let after = seed.evidence().observation;
    assert_eq!(after.result, before.result);
    assert_eq!(after.normalized_event_bytes, before.normalized_event_bytes);
    assert_eq!(after.omitted_events, before.omitted_events);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    (ctx, seed)
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn stdout_rate_limit_after_result_preserves_first_integer_reset() {
    require_case(
        "task_runtime::tests::writer_quota_cases::stdout_rate_limit_after_result_preserves_first_integer_reset",
    );
    let _serial = serial_case();
    let (_ctx, seed) = complete_with_stdout_quota("stdout-quota-integer", "1760000000");
    assert_eq!(status(&seed).as_deref(), Some("failed"));
    let projection = seed.status_text().unwrap();
    assert!(projection.contains("\"source\":\"stream:rate_limit_event\""));
    assert!(projection.contains("\"reset_at\":1760000000"));
    assert!(!projection.contains("\"excerpt\""));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn stdout_rate_limit_preserves_float_reset_and_omits_invalid_reset() {
    require_case(
        "task_runtime::tests::writer_quota_cases::stdout_rate_limit_preserves_float_reset_and_omits_invalid_reset",
    );
    let _serial = serial_case();
    let (_float_ctx, float_seed) = complete_with_stdout_quota("stdout-quota-float", "1500000000.0");
    assert_eq!(status(&float_seed).as_deref(), Some("failed"));
    assert!(
        float_seed
            .status_text()
            .unwrap()
            .contains("\"reset_at\":1500000000.0")
    );
    float_seed.assert_never_accepted();

    let (_invalid_ctx, invalid_seed) =
        complete_with_stdout_quota("stdout-quota-invalid-reset", "true");
    assert_eq!(status(&invalid_seed).as_deref(), Some("failed"));
    let projection = invalid_seed.status_text().unwrap();
    assert!(projection.contains("\"source\":\"stream:rate_limit_event\""));
    assert!(!projection.contains("\"reset_at\""));
    invalid_seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn stdout_rate_limit_latches_first_and_nested_metadata_has_no_authority() {
    require_case(
        "task_runtime::tests::writer_quota_cases::stdout_rate_limit_latches_first_and_nested_metadata_has_no_authority",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stdout-quota-first-positive");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    let nested = rate_limit("1600000000", SESSION, Some("nested-call"));
    driver.capture(&[init_line(), nested, result_line("\"done\"")].concat());
    driver.capture(&rate_limit("1700000000", SESSION, None));
    driver.capture(&rate_limit("1800000000", SESSION, None));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("failed"));
    let projection = seed.status_text().unwrap();
    assert!(projection.contains("\"reset_at\":1700000000"));
    assert!(!projection.contains("1600000000"));
    assert!(!projection.contains("1800000000"));
    seed.assert_never_accepted();

    let (ctx, nested_seed) = seeded("stdout-quota-nested-only");
    let mut driver = Driver::start(&ctx, &nested_seed, &WriterConfig::default());
    driver.spawn_child();
    let nested = rate_limit("1700000000", SESSION, Some("nested-call"));
    driver.capture(&[init_line(), nested, result_line("\"done\"")].concat());
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&nested_seed).as_deref(), Some("completed"));
    assert!(!nested_seed.evidence().observation.observation_gap);
    assert!(
        !nested_seed
            .status_text()
            .unwrap()
            .contains("\"failure_diagnostic\":{")
    );
    nested_seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn stdout_rate_limit_is_disqualified_by_later_capture_gap() {
    require_case(
        "task_runtime::tests::writer_quota_cases::stdout_rate_limit_is_disqualified_by_later_capture_gap",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stdout-quota-after-gap");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(&rate_limit("1760000000", SESSION, None));
    driver.capture(b"malformed line\n");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let evidence = seed.evidence();
    assert!(evidence.observation.observation_gap);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    assert!(
        !seed
            .status_text()
            .unwrap()
            .contains("\"failure_diagnostic\":{")
    );
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn first_diagnostic_wins_across_acknowledged_output_pipes() {
    require_case(
        "task_runtime::tests::writer_quota_cases::first_diagnostic_wins_across_acknowledged_output_pipes",
    );
    let _serial = serial_case();
    let (ctx, stdout_seed) = seeded("stdout-before-stderr-quota");
    let mut driver = Driver::start(&ctx, &stdout_seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(&rate_limit("1760000000", SESSION, None));
    driver.capture_stderr(b"api_error: insufficient_quota\n");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert!(
        stdout_seed
            .status_text()
            .unwrap()
            .contains("\"source\":\"stream:rate_limit_event\"")
    );

    let (ctx, stderr_seed) = seeded("stderr-before-stdout-quota");
    let mut driver = Driver::start(&ctx, &stderr_seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture_stderr(b"api_error: insufficient_quota\n");
    driver.capture(&rate_limit("1760000000", SESSION, None));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert!(
        stderr_seed
            .status_text()
            .unwrap()
            .contains("\"source\":\"stderr\"")
    );
    stderr_seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn foreign_stdout_rate_limit_does_not_set_quota_status() {
    require_case(
        "task_runtime::tests::writer_quota_cases::foreign_stdout_rate_limit_does_not_set_quota_status",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stdout-quota-foreign-session");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(&rate_limit("1760000000", "foreign-session", None));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let evidence = seed.evidence();
    assert!(evidence.observation.observation_gap);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    assert!(
        !seed
            .status_text()
            .unwrap()
            .contains("\"failure_diagnostic\":{")
    );
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn post_result_nonrejection_rate_limit_keeps_strict_refusal() {
    require_case(
        "task_runtime::tests::writer_quota_cases::post_result_nonrejection_rate_limit_keeps_strict_refusal",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stdout-quota-nonrejection-after-result");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(&rate_limit_status("1760000000", SESSION, None, "allowed"));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let evidence = seed.evidence();
    assert!(evidence.observation.observation_gap);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    assert!(
        !seed
            .status_text()
            .unwrap()
            .contains("\"failure_diagnostic\":{")
    );
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn stdout_quota_publication_failure_does_not_promote_shared_diagnostic() {
    require_case(
        "task_runtime::tests::writer_quota_cases::stdout_quota_publication_failure_does_not_promote_shared_diagnostic",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stdout-quota-publication-failure");
    let arm = Arc::new(Arm::default());
    let flush_arm = arm.clone();
    let observed = Arc::new(Mutex::new(None));
    let observed_by_retainer = observed.clone();
    let config = WriterConfig {
        options: Some(Arc::new(move |options| {
            let flush = Arc::new(ArmedFlush::new(options.flush.clone(), flush_arm.clone()));
            options.with_flush(flush)
        })),
        idle: Some(Arc::new(|| Some(Ok(WalMaintenance::Idle)))),
        retained: Some(Arc::new(move |runtime| {
            *observed_by_retainer.lock().unwrap() = Some((
                runtime.diagnostic.is_none(),
                runtime
                    .raw
                    .as_ref()
                    .is_some_and(|raw| raw.is_fully_published()),
            ));
        })),
        ..WriterConfig::default()
    };
    let mut driver = Driver::start(&ctx, &seed, &config);
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    arm.arm(1);
    driver.send_capture(&rate_limit("1760000000", SESSION, None));
    super::writer_cases::wait_until(
        "the writer to retain after quota publication failure",
        || observed.lock().unwrap().is_some(),
    );
    assert_eq!(*observed.lock().unwrap(), Some((true, false)));
    assert!(
        driver
            .receive_ack_within(std::time::Duration::from_millis(200))
            .is_err()
    );
    assert_eq!(status(&seed).as_deref(), Some("running"));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn stdout_diagnostic_wins_over_unterminated_stderr_tail() {
    require_case(
        "task_runtime::tests::writer_quota_cases::stdout_diagnostic_wins_over_unterminated_stderr_tail",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("stdout-before-final-stderr-tail");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture_stderr(b"api_error: insufficient_quota");
    driver.capture(&rate_limit("1760000000", SESSION, None));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let projection = seed.status_text().unwrap();
    assert!(projection.contains("\"source\":\"stream:rate_limit_event\""));
    assert!(projection.contains("\"reset_at\":1760000000"));
    seed.assert_never_accepted();
}
