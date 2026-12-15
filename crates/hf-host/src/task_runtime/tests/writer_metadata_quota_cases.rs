//! Quota ordering and legacy stream gaps around inert root metadata.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line, text_line},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
};
use hf_domain::{process::ProcessExit, task_runtime::CaptureLoss};

fn rate_limit() -> String {
    format!(
        "{{\"type\":\"rate_limit_event\",\"session_id\":\"{SESSION}\",\"rate_limit_info\":{{\"status\":\"rejected\",\"resetsAt\":1760000000}}}}"
    )
}

fn summary() -> String {
    format!("{{\"type\":\"system\",\"subtype\":\"task_summary\",\"session_id\":\"{SESSION}\"}}")
}

fn frame(line: &str) -> Vec<u8> {
    format!("{line}\n").into_bytes()
}

fn quota_order(name: &str, quota_first: bool, split: bool) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let before = seed.evidence().observation;
    let quota = rate_limit();
    let metadata = summary();
    let lines = if quota_first {
        [quota.as_str(), metadata.as_str()]
    } else {
        [metadata.as_str(), quota.as_str()]
    };
    if split {
        for line in lines {
            driver.capture(&frame(line));
        }
    } else {
        let mut tail = frame(lines[0]);
        tail.extend_from_slice(&frame(lines[1]));
        driver.capture(&tail);
    }
    let captured = seed.evidence().observation;
    assert_eq!(captured.result, before.result, "{name}");
    assert_eq!(
        captured.normalized_event_bytes, before.normalized_event_bytes,
        "{name}"
    );
    assert_eq!(captured.omitted_events, before.omitted_events, "{name}");
    assert!(!captured.observation_gap, "{name}");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let terminal = seed.evidence().observation;
    assert_eq!(terminal.result, before.result, "{name}");
    assert!(!terminal.observation_gap, "{name}");
    assert_eq!(status(&seed).as_deref(), Some("failed"), "{name}");
    let text = seed.status_text().unwrap();
    assert!(
        text.contains("\"source\":\"stream:rate_limit_event\""),
        "{text}"
    );
    assert!(text.contains("\"summary\":null"), "{text}");
    seed.assert_never_accepted();
}

fn duplicate_result_keeps_first_witness() {
    let (ctx, seed) = seeded("metadata-duplicate-result");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"original\"")].concat());
    driver.capture(&frame(&summary()));
    let before = seed.evidence().observation;
    driver.capture(&result_line("\"duplicate\""));
    let duplicate = seed.evidence().observation;
    assert!(duplicate.observation_gap);
    assert_eq!(duplicate.result, before.result);
    assert_eq!(
        duplicate.normalized_event_bytes,
        before.normalized_event_bytes
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    let text = seed.status_text().unwrap();
    assert!(text.contains("\"summary\":null"), "{text}");
    assert!(!text.contains("\"failure_diagnostic\":{"), "{text}");
    seed.assert_never_accepted();
}

fn refuse_pre_result_summary(name: &str, summary_line: &str, initialize_first: bool) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    if initialize_first {
        driver.capture(&init_line());
    }
    driver.capture(&frame(summary_line));
    if !initialize_first {
        driver.capture(&init_line());
    }
    driver.capture(&result_line("\"done\""));
    let observed = seed.evidence().observation;
    assert!(observed.observation_gap, "{name}");
    assert!(
        observed.result.is_none(),
        "{name}: result must not be admitted"
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let terminal = seed.evidence().observation;
    assert!(terminal.observation_gap, "{name}");
    assert!(terminal.result.is_none(), "{name}");
    seed.assert_never_accepted();
}

fn refuse_post_result_allowed_metadata(name: &str, line: &str) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let before = seed.evidence().observation;
    assert!(before.result.is_some(), "{name}");
    assert!(!before.observation_gap, "{name}");
    driver.capture(&frame(line));
    let observed = seed.evidence().observation;
    assert!(observed.observation_gap, "{name}");
    assert_eq!(observed.result, before.result, "{name}");
    assert_eq!(
        observed.normalized_event_bytes, before.normalized_event_bytes,
        "{name}"
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let terminal = seed.evidence().observation;
    assert!(terminal.observation_gap, "{name}");
    assert_eq!(terminal.result, before.result, "{name}");
    assert_eq!(status(&seed).as_deref(), Some("completed"), "{name}");
    let text = seed.status_text().unwrap();
    assert!(text.contains("\"summary\":null"), "{text}");
    assert!(!text.contains("\"failure_diagnostic\":{"), "{text}");
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn quota_orders_and_legacy_gaps_preserve_classification() {
    require_case(
        "task_runtime::tests::writer_metadata_quota_cases::quota_orders_and_legacy_gaps_preserve_classification",
    );
    let _serial = serial_case();
    quota_order("metadata-quota-before-whole", true, false);
    quota_order("metadata-quota-after-whole", false, false);
    quota_order("metadata-quota-before-split", true, true);
    quota_order("metadata-quota-after-split", false, true);
    duplicate_result_keeps_first_witness();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pre_result_summaries_without_valid_root_are_refused() {
    require_case(
        "task_runtime::tests::writer_metadata_quota_cases::pre_result_summaries_without_valid_root_are_refused",
    );
    let _serial = serial_case();
    let nested = format!(
        "{{\"type\":\"system\",\"subtype\":\"task_summary\",\"session_id\":\"{SESSION}\",\"parent_tool_use_id\":\"tool-1\"}}"
    );
    let uninitialized = format!(
        "{{\"type\":\"system\",\"subtype\":\"task_summary\",\"session_id\":\"{SESSION}\"}}"
    );
    refuse_pre_result_summary("metadata-nested-before-result", &nested, true);
    refuse_pre_result_summary("metadata-summary-before-init", &uninitialized, false);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn late_assistant_activity_after_summary_marks_a_gap() {
    require_case(
        "task_runtime::tests::writer_metadata_quota_cases::late_assistant_activity_after_summary_marks_a_gap",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("metadata-late-assistant-activity");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"done\"")].concat());
    let metadata = summary();
    driver.capture(&frame(&metadata));
    let before = seed.evidence().observation;
    assert!(before.result.is_some());
    assert!(!before.observation_gap);
    driver.capture(&text_line(81));
    let activity = seed.evidence().observation;
    assert!(activity.observation_gap);
    assert_eq!(activity.result, before.result);
    assert_eq!(
        activity.normalized_event_bytes,
        before.normalized_event_bytes
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let terminal = seed.evidence().observation;
    assert!(terminal.observation_gap);
    assert_eq!(terminal.result, before.result);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    let text = seed.status_text().unwrap();
    assert!(text.contains("\"summary\":null"), "{text}");
    assert!(!text.contains("\"failure_diagnostic\":{"), "{text}");
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn post_result_allowed_rate_metadata_refuses_nonroot_and_effects() {
    require_case(
        "task_runtime::tests::writer_metadata_quota_cases::post_result_allowed_rate_metadata_refuses_nonroot_and_effects",
    );
    let _serial = serial_case();
    let nested = format!(
        "{{\"type\":\"rate_limit_event\",\"session_id\":\"{SESSION}\",\"parent_tool_use_id\":\"tool-1\",\"rate_limit_info\":{{\"status\":\"allowed\"}}}}"
    );
    let foreign = "{\"type\":\"rate_limit_event\",\"session_id\":\"foreign\",\"rate_limit_info\":{\"status\":\"allowed\"}}";
    let effect = format!(
        "{{\"type\":\"rate_limit_event\",\"session_id\":\"{SESSION}\",\"rate_limit_info\":{{\"status\":\"allowed\"}},\"message\":{{\"type\":\"tool_use\"}}}}"
    );
    refuse_post_result_allowed_metadata("metadata-rate-nested", &nested);
    refuse_post_result_allowed_metadata("metadata-rate-foreign", foreign);
    refuse_post_result_allowed_metadata("metadata-rate-effect", &effect);
}
