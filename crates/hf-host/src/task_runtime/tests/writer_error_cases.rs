//! Strict ordinary-writer handling for Claude quota error envelopes.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
};
use hf_domain::{process::ProcessExit, task_runtime::CaptureLoss};

const POSITIVE: [&str; 5] = [
    "error_envelope_429",
    "error_envelope_bool_status",
    "error_envelope_data_reset",
    "error_envelope_reset_null",
    "error_envelope_usage",
];
const NEGATIVE: [&str; 3] = [
    "error_envelope_401",
    "error_envelope_503",
    "error_envelope_other",
];

struct Fixture {
    error: Vec<u8>,
    result: Vec<u8>,
}

fn fixture(name: &str) -> Fixture {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../hf-interfaces/tests/fixtures/claude_stream_synthetic/"
    );
    let file = std::fs::read_to_string(format!("{root}{name}/stdout.jsonl")).unwrap();
    let mut lines = file.lines();
    lines.next().unwrap();
    let error = lines.next().unwrap().as_bytes().to_vec();
    let result = lines
        .next()
        .unwrap()
        .replace("\"s1\"", &format!("\"{SESSION}\""));
    let mut result = result.into_bytes();
    result.push(b'\n');
    Fixture { error, result }
}

fn send_error(driver: &mut Driver, line: &[u8]) -> hf_domain::task_runtime::WriterAcknowledgement {
    let mut framed = line.to_vec();
    if framed.last() != Some(&b'\n') {
        framed.push(b'\n');
    }
    framed
        .chunks(9)
        .map(|chunk| driver.capture(chunk))
        .last()
        .unwrap()
}

fn explicit_error(session: &str) -> Vec<u8> {
    format!(
        "{{\"type\":\"error\",\"session_id\":{session},\"error\":{{\"type\":\"rate_limit_error\",\"status\":429}}}}\n"
    )
    .into_bytes()
}

fn assert_positive_fixture(name: &str, index: usize) {
    let f = fixture(name);
    let (ctx, seed) = seeded(&format!("quota-error-positive-{index}"));
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    let before_error = seed.evidence().observation;
    let error_ack = send_error(&mut driver, &f.error);
    assert!(
        error_ack.close_input,
        "{name}: input closes on error acknowledgement"
    );
    let after_error = seed.evidence().observation;
    assert_eq!(after_error.result, before_error.result, "{name}");
    assert_eq!(
        after_error.normalized_event_bytes, before_error.normalized_event_bytes,
        "{name}"
    );
    assert_eq!(
        after_error.omitted_events, before_error.omitted_events,
        "{name}"
    );
    assert!(!after_error.observation_gap, "{name}");
    assert!(
        driver.capture(&f.result).close_input,
        "{name}: close remains acknowledged"
    );
    let before_finish = seed.evidence().observation;
    assert!(before_finish.result.is_some(), "{name}");
    assert!(!before_finish.observation_gap, "{name}");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let after_finish = seed.evidence().observation;
    assert_eq!(after_finish.result, before_finish.result, "{name}");
    assert!(!after_finish.observation_gap, "{name}");
    assert_quota_projection(name, &seed);
    seed.assert_never_accepted();
}

fn assert_quota_projection(name: &str, seed: &super::harness::Seed) {
    assert_eq!(status(seed).as_deref(), Some("failed"), "{name}");
    let projection = seed.status_text().unwrap();
    assert!(projection.contains("\"source\":\"stream:error\""), "{name}");
    match name {
        "error_envelope_429" | "error_envelope_bool_status" | "error_envelope_reset_null" => {
            assert!(!projection.contains("\"reset_at\""), "{name}")
        }
        "error_envelope_data_reset" => assert!(projection.contains("\"reset_at\":5"), "{name}"),
        "error_envelope_usage" => {
            assert!(projection.contains("2026-12-14T10:00:00+07:00"), "{name}")
        }
        _ => unreachable!(),
    }
}

fn assert_error_vs_stderr_order(error_first: bool) {
    let name = if error_first {
        "stream-error-before-stderr"
    } else {
        "stderr-before-stream-error"
    };
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let error = fixture(if error_first {
        "error_envelope_data_reset"
    } else {
        "error_envelope_429"
    })
    .error;
    if error_first {
        send_error(&mut driver, &error);
        send_error(
            &mut driver,
            br#"{"type":"error","error":{"name":"rate_limit_exceeded","data":{"reset_at":9}}}"#,
        );
        driver.capture_stderr(b"api_error: insufficient_quota\n");
    } else {
        driver.capture_stderr(b"api_error: insufficient_quota\n");
        send_error(&mut driver, &error);
    }
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let source = if error_first {
        "stream:error"
    } else {
        "stderr"
    };
    assert!(
        seed.status_text()
            .unwrap()
            .contains(&format!("\"source\":\"{source}\""))
    );
    if error_first {
        assert!(seed.status_text().unwrap().contains("\"reset_at\":5"));
        assert!(!seed.status_text().unwrap().contains("\"reset_at\":9"));
    }
    seed.assert_never_accepted();
}

fn assert_rejected_after_result(label: &str, line: &[u8]) {
    let (ctx, seed) = seeded(label);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    send_error(&mut driver, line);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let evidence = seed.evidence();
    assert!(evidence.observation.observation_gap, "{label}");
    assert_eq!(status(&seed).as_deref(), Some("completed"), "{label}");
    assert!(
        !seed
            .status_text()
            .unwrap()
            .contains("\"failure_diagnostic\":{"),
        "{label}"
    );
    seed.assert_never_accepted();
}

fn assert_rejected_before_result(line: &[u8]) {
    let (ctx, seed) = seeded("quota-error-before-result");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    send_error(&mut driver, line);
    driver.capture(&result_line("\"done\""));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let evidence = seed.evidence();
    assert!(evidence.observation.observation_gap);
    assert!(evidence.observation.result.is_none());
    assert_eq!(status(&seed).as_deref(), Some("failed"));
    assert!(
        !seed
            .status_text()
            .unwrap()
            .contains("\"failure_diagnostic\":{")
    );
    seed.assert_never_accepted();
}

fn assert_quota_error_before_init_is_refused(line: &[u8]) {
    let (ctx, seed) = seeded("quota-error-before-init");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    let ack = send_error(&mut driver, line);
    assert!(ack.close_input);
    assert!(!ack.terminal);
    assert!(
        driver
            .finish(ProcessExit::Code(1), CaptureLoss::None)
            .terminal
    );
    assert!(seed.evidence().observation.observation_gap);
    assert_eq!(status(&seed).as_deref(), Some("failed"));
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
fn pinned_positive_error_envelopes_fail_without_gaps_and_keep_the_result_witness() {
    require_case(
        "task_runtime::tests::writer_error_cases::pinned_positive_error_envelopes_fail_without_gaps_and_keep_the_result_witness",
    );
    let _serial = serial_case();
    for (index, name) in POSITIVE.into_iter().enumerate() {
        assert_positive_fixture(name, index);
    }
    assert_error_vs_stderr_order(true);
    assert_error_vs_stderr_order(false);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn quota_error_without_result_closes_input_then_settles_failed() {
    require_case(
        "task_runtime::tests::writer_error_cases::quota_error_without_result_closes_input_then_settles_failed",
    );
    let _serial = serial_case();
    let cases = [
        fixture("error_envelope_429").error,
        explicit_error(&format!("\"{SESSION}\"")),
    ];
    for (index, line) in cases.into_iter().enumerate() {
        let (ctx, seed) = seeded(&format!("quota-error-no-result-{index}"));
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        driver.capture(&init_line());
        let mut framed = line;
        if framed.last() != Some(&b'\n') {
            framed.push(b'\n');
        }
        let ack = driver.capture(&framed);
        assert!(ack.close_input);
        assert!(!ack.terminal);
        assert!(
            driver
                .finish(ProcessExit::Code(1), CaptureLoss::None)
                .terminal
        );
        assert_eq!(status(&seed).as_deref(), Some("failed"));
        assert!(
            seed.status_text()
                .unwrap()
                .contains("\"source\":\"stream:error\"")
        );
        seed.assert_never_accepted();
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn negative_error_envelopes_keep_strict_gap_and_prior_result_behavior() {
    require_case(
        "task_runtime::tests::writer_error_cases::negative_error_envelopes_keep_strict_gap_and_prior_result_behavior",
    );
    let _serial = serial_case();
    for name in NEGATIVE {
        assert_rejected_after_result(
            &format!("quota-error-negative-{name}"),
            &fixture(name).error,
        );
    }
    for (index, line) in [explicit_error("\"foreign\""), explicit_error("null")]
        .into_iter()
        .enumerate()
    {
        assert_rejected_after_result(&format!("quota-error-invalid-session-{index}"), &line);
    }
    assert_rejected_before_result(&fixture("error_envelope_401").error);
    assert_quota_error_before_init_is_refused(&fixture("error_envelope_429").error);
}
