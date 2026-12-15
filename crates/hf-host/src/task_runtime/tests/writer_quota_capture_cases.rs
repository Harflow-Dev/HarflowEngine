//! Private quota facts are committed with the original capture, before terminal settlement.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line},
    harness::{Seed, WriterConfig, deadline},
    serial_case,
    writer_cases::{seeded, status},
};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    process::ProcessExit,
    stream_observation::{DiagnosticSource, JsonText, ResetAt},
    task_lifecycle::CancelRequest,
    task_runtime::{CaptureLoss, WriterOperation, WriterOutcome},
};

fn rate_limit() -> Vec<u8> {
    format!(
        "{{\"type\":\"rate_limit_event\",\"session_id\":\"{SESSION}\",\"rate_limit_info\":{{\"status\":\"rejected\",\"resetsAt\":1760000000}}}}\n"
    )
    .into_bytes()
}

fn assert_no_quota(seed: &Seed) {
    assert!(
        seed.store()
            .read_private_quota_capture(&seed.binding, deadline())
            .unwrap()
            .is_none()
    );
}

fn read_quota(seed: &Seed) -> Option<hf_application::quota_capture::QuotaCaptureFact> {
    seed.store()
        .read_private_quota_capture(&seed.binding, deadline())
        .unwrap()
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn private_quota_fact_follows_committed_capture_across_both_pipes() {
    require_case(
        "task_runtime::tests::writer_quota_capture_cases::private_quota_fact_follows_committed_capture_across_both_pipes",
    );
    let _serial = serial_case();
    for stdout_first in [true, false] {
        let (ctx, seed) = seeded(if stdout_first {
            "private-stdout-first"
        } else {
            "private-stderr-first"
        });
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        driver.capture(&[init_line(), result_line("\"done\"")].concat());
        assert_no_quota(&seed);
        let stdout = rate_limit();
        // Binary stderr is deliberately not valid UTF-8 before the diagnostic.
        let stderr = b"api_error: insufficient_quota \xff\n";
        let (source, line) = if stdout_first {
            for part in stdout.chunks(11) {
                driver.capture(part);
            }
            (
                DiagnosticSource::Stream("stream:rate_limit_event"),
                stdout.as_slice(),
            )
        } else {
            driver.capture_stderr(&stderr[..9]);
            assert_no_quota(&seed);
            driver.capture_stderr(&stderr[9..]);
            (DiagnosticSource::Stderr, &stderr[..])
        };
        let fact = read_quota(&seed).unwrap();
        assert_eq!(fact.diagnostic.source, source);
        assert_eq!(
            fact.diagnostic.reset_at,
            stdout_first.then(|| ResetAt::Number(JsonText("1760000000".into())))
        );
        assert_eq!(
            (fact.start, fact.end),
            if stdout_first {
                let end = seed.evidence().observation.stdout_end;
                (end - line.len() as u64, end)
            } else {
                (0, line.len() as u64)
            }
        );
        assert_eq!(fact.digest, hf_storage::Sha256Digest.digest_parts(&[line]));
        if stdout_first {
            driver.capture_stderr(stderr);
        } else {
            driver.capture(&stdout);
        }
        driver.capture_stderr(b"later stderr\n");
        assert_eq!(read_quota(&seed), Some(fact.clone()));
        assert!(
            driver
                .finish(ProcessExit::Code(0), CaptureLoss::None)
                .terminal
        );
        assert_eq!(status(&seed).as_deref(), Some("failed"));
        assert_eq!(read_quota(&seed), Some(fact));
        seed.assert_never_accepted();
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn private_quota_fact_survives_gap_and_adopted_cancel_without_public_disclosure() {
    require_case(
        "task_runtime::tests::writer_quota_capture_cases::private_quota_fact_survives_gap_and_adopted_cancel_without_public_disclosure",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("private-quota-gap");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    driver.capture(&[rate_limit(), b"malformed line\n".to_vec()].concat());
    let fact = seed
        .store()
        .read_private_quota_capture(&seed.binding, deadline())
        .unwrap()
        .unwrap();
    assert_eq!(
        fact.diagnostic.source,
        DiagnosticSource::Stream("stream:rate_limit_event")
    );
    assert!(seed.evidence().observation.observation_gap);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    assert!(
        !seed
            .status_text()
            .unwrap()
            .contains("\"failure_diagnostic\":{")
    );
    assert_eq!(
        seed.store()
            .read_private_quota_capture(&seed.binding, deadline())
            .unwrap(),
        Some(fact)
    );

    let (ctx, seed) = seeded("private-quota-cancel");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let request = CancelRequest {
        binding: seed.binding.clone(),
        reason: "user_requested".into(),
        requested_at: "2026-11-20T10:01:00Z".into(),
    };
    assert!(matches!(
        seed.store().request_cancel(&request, deadline()).unwrap(),
        hf_domain::task_lifecycle::CancelRequestOutcome::Requested(_)
    ));
    driver.command_with_outcome(WriterOperation::PollCancel, WriterOutcome::Adopted);
    driver.capture_stderr(b"api_error: insufficient_quota\n");
    let fact = seed
        .store()
        .read_private_quota_capture(&seed.binding, deadline())
        .unwrap()
        .unwrap();
    assert_eq!(fact.diagnostic.source, DiagnosticSource::Stderr);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("cancelled"));
    assert_eq!(
        seed.store()
            .read_private_quota_capture(&seed.binding, deadline())
            .unwrap(),
        Some(fact)
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn unterminated_and_unsupported_quota_lines_leave_no_private_fact() {
    require_case(
        "task_runtime::tests::writer_quota_capture_cases::unterminated_and_unsupported_quota_lines_leave_no_private_fact",
    );
    let _serial = serial_case();
    for (name, line, expected_status) in [
        (
            "private-quota-tail",
            &b"api_error: insufficient_quota"[..],
            "failed",
        ),
        (
            "private-quota-outage",
            &b"Error: 503 usage_limit_reached\n"[..],
            "completed",
        ),
    ] {
        let (ctx, seed) = seeded(name);
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        driver.capture(&[init_line(), result_line("\"done\"")].concat());
        driver.capture_stderr(line);
        assert!(
            seed.store()
                .read_private_quota_capture(&seed.binding, deadline())
                .unwrap()
                .is_none()
        );
        assert!(
            driver
                .finish(ProcessExit::Code(0), CaptureLoss::None)
                .terminal
        );
        assert!(
            seed.store()
                .read_private_quota_capture(&seed.binding, deadline())
                .unwrap()
                .is_none()
        );
        assert_eq!(status(&seed).as_deref(), Some(expected_status));
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn stream_error_private_fact_binds_original_line() {
    require_case(
        "task_runtime::tests::writer_quota_capture_cases::stream_error_private_fact_binds_original_line",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("private-stream-error");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    let start = seed.evidence().observation.stdout_end;
    let fixture = include_str!(
        "../../../../hf-interfaces/tests/fixtures/claude_stream_synthetic/error_envelope_data_reset/stdout.jsonl"
    );
    let mut line = fixture.lines().nth(1).unwrap().as_bytes().to_vec();
    line.push(b'\n');
    for chunk in line.chunks(9) {
        driver.capture(chunk);
    }
    let fact = seed
        .store()
        .read_private_quota_capture(&seed.binding, deadline())
        .unwrap()
        .unwrap();
    assert_eq!(
        fact.diagnostic.source,
        DiagnosticSource::Stream("stream:error")
    );
    assert_eq!(
        fact.diagnostic.reset_at,
        Some(ResetAt::Number(JsonText("5".into())))
    );
    assert_eq!((fact.start, fact.end), (start, start + line.len() as u64));
    assert_eq!(fact.digest, hf_storage::Sha256Digest.digest_parts(&[&line]));
    driver.capture(&result_line("\"done\""));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("failed"));
    assert_eq!(
        seed.store()
            .read_private_quota_capture(&seed.binding, deadline())
            .unwrap(),
        Some(fact)
    );
}
