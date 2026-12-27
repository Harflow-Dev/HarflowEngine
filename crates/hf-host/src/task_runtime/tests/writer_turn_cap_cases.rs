//! Strict root turn-cap settlement through the ordinary writer.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line},
    harness::{Ctx, Seed, WriterConfig},
    serial_case,
    writer_cases::{seeded, status},
};
use hf_domain::{process::ProcessExit, task_runtime::CaptureLoss};

fn turn_cap(is_error: bool) -> Vec<u8> {
    let fixture = if is_error {
        include_str!(
            "../../../../hf-interfaces/tests/fixtures/claude_stream_synthetic/max_turns/stdout.jsonl"
        )
    } else {
        include_str!(
            "../../../../hf-interfaces/tests/fixtures/claude_stream_synthetic/max_turns_not_error/stdout.jsonl"
        )
    };
    fixture
        .split_inclusive('\n')
        .next_back()
        .unwrap()
        .replace("\"s1\"", &format!("\"{SESSION}\""))
        .into_bytes()
}

fn expected_digest(is_error: bool) -> &'static str {
    match is_error {
        false => "e5754b01cf8ff1de48dd345c319871c4ca78b51353b451bde14fae804baa8bb7",
        true => "4d59cb81e900d12c43fadbf69eaf7ec614051f367a4125b81a5ff4415e2ce10b",
    }
}

fn usage_event_bytes(task: &str, start: usize, is_error: bool) -> u64 {
    let turns = if is_error { 3 } else { 1 };
    // The timestamp placeholder has the writer's fixed microsecond width.
    let event = format!(
        r#"{{"format":"harflow.event","kind":"usage","num_turns":{turns},"observed_at":"2026-01-01T00:00:00.000000+00:00","product":"harflow","product_version":"{}","raw_offset":{start},"seq":2,"source_ts":null,"task_id":"{task}","total_cost_usd":0.0123,"usage":{{"input_tokens":3,"output_tokens":4,"service_tier":"standard"}},"v":1}}"#,
        hf_domain::ctl::identity::PRODUCT_VERSION,
    );
    event.len() as u64 + 1
}

fn quota_diagnostic(source: &str) -> Vec<u8> {
    match source {
        "stderr" => b"api_error: insufficient_quota\n".to_vec(),
        "stream:error" => format!("{{\"type\":\"error\",\"session_id\":\"{SESSION}\",\"error\":{{\"type\":\"rate_limit_error\",\"status\":429}}}}\n").into_bytes(),
        _ => format!("{{\"type\":\"rate_limit_event\",\"session_id\":\"{SESSION}\",\"rate_limit_info\":{{\"status\":\"rejected\",\"resetsAt\":1760000000}}}}\n").into_bytes(),
    }
}

fn run_quota_precedence(name: &str, cap_first: bool, source: &str) -> (Ctx, Seed) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    let diagnostic = quota_diagnostic(source);
    if cap_first {
        driver.capture(&turn_cap(false));
    }
    let before_diagnostic = seed.evidence().observation;
    if source == "stderr" {
        driver.capture_stderr(&diagnostic);
    } else {
        driver.capture(&diagnostic);
    }
    let after_diagnostic = seed.evidence().observation;
    assert_eq!(after_diagnostic.result, before_diagnostic.result);
    assert_eq!(
        after_diagnostic.normalized_event_bytes,
        before_diagnostic.normalized_event_bytes
    );
    assert_eq!(
        after_diagnostic.omitted_events,
        before_diagnostic.omitted_events
    );
    assert!(!after_diagnostic.observation_gap);
    if !cap_first {
        driver.capture(&turn_cap(false));
    }
    let before_finish = seed.evidence().observation;
    let witness = before_finish
        .result
        .as_ref()
        .expect("root turn-cap witness admitted");
    assert!(!witness.success);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(seed.evidence().observation.result, before_finish.result);
    (ctx, seed)
}

fn settle(name: &str, is_error: bool, exit: ProcessExit) -> (Ctx, Seed) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    let before = seed.evidence().observation;
    let line = turn_cap(is_error);
    let ack = driver.capture(&line);
    assert!(ack.close_input, "strict root result closes input");
    let admitted = seed.evidence().observation;
    assert_eq!(
        admitted.normalized_event_bytes,
        before.normalized_event_bytes
            + usage_event_bytes(seed.binding.task.as_str(), init_line().len(), is_error)
    );
    assert_eq!(admitted.omitted_events, before.omitted_events);
    let witness = admitted.result.as_ref().expect("result witness committed");
    assert!(!witness.success);
    assert_eq!(witness.source_end, (init_line().len() + line.len()) as u64);
    assert_eq!(witness.digest.as_str(), expected_digest(is_error));
    assert!(!admitted.observation_gap);
    assert!(driver.finish(exit, CaptureLoss::None).terminal);
    (ctx, seed)
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn admitted_root_turn_cap_times_out_for_exit_shapes_and_both_error_flags() {
    require_case(
        "task_runtime::tests::writer_turn_cap_cases::admitted_root_turn_cap_times_out_for_exit_shapes_and_both_error_flags",
    );
    let _serial = serial_case();
    for (name, is_error, exit) in [
        ("turn-cap-zero-false", false, ProcessExit::Code(0)),
        ("turn-cap-zero-true", true, ProcessExit::Code(0)),
        ("turn-cap-nonzero-false", false, ProcessExit::Code(17)),
        ("turn-cap-nonzero-true", true, ProcessExit::Code(17)),
        ("turn-cap-signal-false", false, ProcessExit::Signal(9)),
        ("turn-cap-signal-true", true, ProcessExit::Signal(9)),
    ] {
        let (_ctx, seed) = settle(name, is_error, exit);
        assert_eq!(status(&seed).as_deref(), Some("timed_out"), "{name}");
        seed.assert_never_accepted();
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn nested_cap_is_not_a_root_turn_cap_and_capture_gap_suppresses_classification() {
    require_case(
        "task_runtime::tests::writer_turn_cap_cases::nested_cap_is_not_a_root_turn_cap_and_capture_gap_suppresses_classification",
    );
    let _serial = serial_case();
    let (ctx, nested) = seeded("nested-turn-cap");
    let mut driver = Driver::start(&ctx, &nested, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    driver.capture(format!("{{\"type\":\"result\",\"subtype\":\"error_max_turns\",\"is_error\":false,\"session_id\":\"{SESSION}\",\"parent_tool_use_id\":\"nested\"}}\n").as_bytes());
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&nested).as_deref(), Some("failed"));
    assert!(nested.evidence().observation.result.is_none());
    assert!(!nested.evidence().observation.observation_gap);
    nested.assert_never_accepted();

    let (ctx, gap) = seeded("turn-cap-later-gap");
    let mut driver = Driver::start(&ctx, &gap, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), turn_cap(false)].concat());
    driver.capture(b"malformed later line\n");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert!(gap.evidence().observation.observation_gap);
    assert_eq!(status(&gap).as_deref(), Some("failed"));
    gap.assert_never_accepted();

    let (ctx, duplicate) = seeded("turn-cap-duplicate");
    let mut driver = Driver::start(&ctx, &duplicate, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    driver.capture(&turn_cap(false));
    driver.capture(&turn_cap(false));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert!(duplicate.evidence().observation.observation_gap);
    assert_eq!(status(&duplicate).as_deref(), Some("failed"));
    duplicate.assert_never_accepted();

    let (ctx, loss) = seeded("turn-cap-capture-loss");
    let mut driver = Driver::start(&ctx, &loss, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), turn_cap(false)].concat());
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::Stall)
            .terminal
    );
    let observation = loss.evidence().observation;
    assert!(observation.capture_known_loss);
    assert_eq!(status(&loss).as_deref(), Some("failed"));
    loss.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn acknowledged_quota_diagnostic_precedes_turn_cap_on_both_pipes() {
    require_case(
        "task_runtime::tests::writer_turn_cap_cases::acknowledged_quota_diagnostic_precedes_turn_cap_on_both_pipes",
    );
    let _serial = serial_case();
    for (name, cap_first, stderr, source) in [
        (
            "quota-stdout-before-cap",
            false,
            false,
            "stream:rate_limit_event",
        ),
        (
            "quota-stdout-after-cap",
            true,
            false,
            "stream:rate_limit_event",
        ),
        ("quota-stderr-before-cap", false, true, "stderr"),
        ("quota-stderr-after-cap", true, true, "stderr"),
    ] {
        let diagnostic = if stderr { "stderr" } else { "rate_event" };
        let (_ctx, seed) = run_quota_precedence(name, cap_first, diagnostic);
        assert_eq!(status(&seed).as_deref(), Some("failed"), "{name}");
        assert!(
            seed.status_text()
                .unwrap()
                .contains(&format!("\"source\":\"{source}\"")),
            "{name}"
        );
        seed.assert_never_accepted();
    }
    let (_ctx, seed) = run_quota_precedence("quota-stream-error-before-cap", false, "stream:error");
    assert_eq!(status(&seed).as_deref(), Some("failed"));
    assert!(
        seed.status_text()
            .unwrap()
            .contains("\"source\":\"stream:error\"")
    );
    seed.assert_never_accepted();
    let (_ctx, seed) = run_quota_precedence("quota-stream-error-after-cap", true, "stream:error");
    assert_eq!(status(&seed).as_deref(), Some("failed"));
    assert!(
        seed.status_text()
            .unwrap()
            .contains("\"source\":\"stream:error\"")
    );
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn adopted_cancel_remains_the_terminal_outcome_after_turn_cap() {
    require_case(
        "task_runtime::tests::writer_turn_cap_cases::adopted_cancel_remains_the_terminal_outcome_after_turn_cap",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("turn-cap-adopted-cancel");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), turn_cap(false)].concat());
    let request = hf_domain::task_lifecycle::CancelRequest {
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
    assert_eq!(status(&seed).as_deref(), Some("cancelled"));
    assert_eq!(
        seed.evidence()
            .cancel
            .as_ref()
            .map(|intent| intent.sequence),
        Some(1)
    );
    assert!(
        !seed
            .store()
            .launch_acceptance_recorded(&seed.binding, super::harness::deadline())
            .unwrap()
    );
    assert_ne!(
        seed.evidence().ownership.phase,
        hf_domain::ownership::Phase::AcceptanceRecorded
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn turn_cap_requires_a_terminated_line_and_the_exact_subtype() {
    require_case(
        "task_runtime::tests::writer_turn_cap_cases::turn_cap_requires_a_terminated_line_and_the_exact_subtype",
    );
    let _serial = serial_case();
    let other = String::from_utf8(turn_cap(true))
        .unwrap()
        .replace("error_max_turns", "error_during_execution");
    let cap = turn_cap(false);
    for (name, line, admitted) in [
        ("other-result-subtype", other.as_bytes(), true),
        (
            "unterminated-turn-cap",
            cap.strip_suffix(b"\n").unwrap(),
            false,
        ),
    ] {
        let (ctx, seed) = seeded(name);
        let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
        driver.spawn_child();
        driver.capture(&init_line());
        assert_eq!(driver.capture(line).close_input, admitted);
        let observation = seed.evidence().observation;
        assert_eq!(
            observation.result.as_ref().map(|witness| witness.success),
            admitted.then_some(false)
        );
        assert!(
            driver
                .finish(ProcessExit::Code(0), CaptureLoss::None)
                .terminal
        );
        assert_eq!(status(&seed).as_deref(), Some("failed"), "{name}");
        seed.assert_never_accepted();
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn turn_cap_does_not_disclose_permission_denials_or_summary() {
    require_case(
        "task_runtime::tests::writer_turn_cap_cases::turn_cap_does_not_disclose_permission_denials_or_summary",
    );
    let _serial = serial_case();
    let cap = String::from_utf8(turn_cap(false)).unwrap();
    let result = cap.strip_suffix("}\n").unwrap();
    let line = format!(
        r#"{result}, "permission_denials": [{{"tool_use_id":"id1","tool_name":"Read","tool_input":{{"secret":"not retained"}}}}]}}"#,
    ) + "\n";

    let (ctx, seed) = seeded("turn-cap-denials");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&init_line());
    assert!(driver.capture(line.as_bytes()).close_input);
    assert_eq!(
        seed.evidence()
            .observation
            .result
            .map(|witness| witness.success),
        Some(false)
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("timed_out"));
    let terminal = seed.status_text().unwrap();
    assert!(terminal.contains(r#""permission_denials":[]"#));
    assert!(terminal.contains(r#""denial_categories":[]"#));
    assert!(terminal.contains(r#""summary":null"#));
    seed.assert_never_accepted();
}
