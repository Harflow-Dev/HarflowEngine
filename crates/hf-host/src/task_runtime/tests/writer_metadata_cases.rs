//! Strict writer handling for inert root Claude metadata.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
};
use hf_domain::{process::ProcessExit, task_runtime::CaptureLoss};

const SYNTHETIC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../hf-interfaces/tests/fixtures/claude_stream_synthetic/post_result_metadata/stdout.jsonl"
);
const R06: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../hf-interfaces/tests/fixtures/claude_fake_r06_tool_use/stdout.jsonl"
);
const R07: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../hf-interfaces/tests/fixtures/claude_fake_r07_permission_denied/stdout.jsonl"
);

fn send_chunks(driver: &mut Driver, bytes: &[u8]) {
    for chunk in bytes.chunks(2048) {
        driver.capture(chunk);
    }
}

fn adapt_session(line: &str) -> String {
    line.replace("\"s1\"", &format!("\"{SESSION}\""))
        .replace("00000000-0000-4000-8000-000000000001", SESSION)
}

fn replay(
    name: &str,
    lines: &[String],
    split: bool,
) -> (super::harness::Ctx, super::harness::Seed) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    send_chunks(&mut driver, &init_line());
    for line in lines {
        let before = seed.evidence().observation;
        let mut framed = line.as_bytes().to_vec();
        framed.push(b'\n');
        if split && (line.contains("task_summary") || line.contains("rate_limit_event")) {
            for fragment in framed.chunks(7) {
                driver.capture(fragment);
            }
        } else {
            send_chunks(&mut driver, &framed);
        }
        if line.contains("task_summary") || line.contains("rate_limit_event") {
            let after = seed.evidence().observation;
            assert_eq!(
                after.result, before.result,
                "{name}: metadata preserves witness"
            );
            assert_eq!(
                after.normalized_event_bytes, before.normalized_event_bytes,
                "{name}: metadata emits no normalized event"
            );
            assert_eq!(after.omitted_events, before.omitted_events, "{name}");
        }
    }
    let observation = seed.evidence().observation;
    assert!(
        observation.result.is_some(),
        "{name}: result witness retained"
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("completed"), "{name}");
    seed.assert_never_accepted();
    (ctx, seed)
}

fn replay_pinned(
    name: &str,
    lines: &[String],
    whole_tail: bool,
) -> (super::harness::Ctx, super::harness::Seed) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    if whole_tail {
        let result = lines
            .iter()
            .position(|line| compact_json(line).contains("\"type\":\"result\""))
            .expect("pinned result");
        let prefix = framed_lines(&lines[..=result]);
        send_chunks(&mut driver, &prefix);
        let before = seed.evidence().observation;
        let tail = framed_lines(&lines[result + 1..]);
        send_chunks(&mut driver, &tail);
        let after = seed.evidence().observation;
        assert_eq!(after.result, before.result, "{name}: tail witness");
        assert_eq!(
            after.normalized_event_bytes, before.normalized_event_bytes,
            "{name}: tail events"
        );
        assert_eq!(after.omitted_events, before.omitted_events, "{name}");
    } else {
        for line in lines {
            let before = seed.evidence().observation;
            let mut framed = line.as_bytes().to_vec();
            framed.push(b'\n');
            if line.contains("task_summary") || line.contains("rate_limit_event") {
                for fragment in framed.chunks(7) {
                    driver.capture(fragment);
                }
                let after = seed.evidence().observation;
                assert_eq!(after.result, before.result, "{name}: metadata witness");
                assert_eq!(
                    after.normalized_event_bytes, before.normalized_event_bytes,
                    "{name}: metadata events"
                );
                assert_eq!(after.omitted_events, before.omitted_events, "{name}");
            } else {
                send_chunks(&mut driver, &framed);
            }
        }
    }
    assert!(
        seed.evidence().observation.result.is_some(),
        "{name}: result witness"
    );
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(status(&seed).as_deref(), Some("completed"), "{name}");
    seed.assert_never_accepted();
    (ctx, seed)
}

fn compact_json(line: &str) -> String {
    line.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn framed_lines(lines: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for line in lines {
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
    }
    bytes
}

fn assert_inert(seed: &super::harness::Seed, summary: &str) {
    let evidence = seed.evidence().observation;
    assert!(!evidence.observation_gap);
    let result = evidence.result.expect("result witness");
    assert!(result.success);
    let text = seed.status_text().unwrap();
    assert!(
        text.contains(&format!("\"summary\":\"{summary}\"")),
        "{text}"
    );
    assert!(!text.contains("\"failure_diagnostic\":{"));
}

fn synthetic_lines() -> Vec<String> {
    std::fs::read_to_string(SYNTHETIC)
        .unwrap()
        .lines()
        .map(adapt_session)
        .collect()
}

fn rejected_summary_variants() -> Vec<String> {
    let base =
        format!("{{\"type\":\"system\",\"subtype\":\"task_summary\",\"session_id\":\"{SESSION}\"");
    [
        format!("{base},\"extra\":true}}"),
        format!("{base},\"detail\":{{}}}}"),
        format!("{base},\"uuid\":null}}"),
        format!("{base},\"uuid\":\"not-a-uuid\"}}"),
        format!("{base},\"parent_tool_use_id\":\"nested\"}}"),
        "{\"type\":\"system\",\"subtype\":\"task_summary\",\"session_id\":\"foreign\"}".to_owned(),
        "{\"type\":\"system\",\"subtype\":\"task_summary\"}".into(),
        format!("{base},\"detail\":\"{}\"}}", "x".repeat(4097)),
    ]
    .into_iter()
    .collect()
}

fn rate_status(status: Option<&str>) -> String {
    let info = status.map_or_else(String::new, |value| {
        format!(",\"rate_limit_info\":{{\"status\":\"{value}\",\"resetsAt\":1760000000}}")
    });
    format!("{{\"type\":\"rate_limit_event\",\"session_id\":\"{SESSION}\"{info}}}")
}

fn valid_detail_line(detail: &str) -> String {
    format!(
        "{{\"type\":\"system\",\"subtype\":\"task_summary\",\"session_id\":\"{SESSION}\",\"parent_tool_use_id\":null,\"detail\":\"{detail}\",\"uuid\":\"00000000-0000-4000-8000-000000000001\"}}"
    )
}

fn check_rejected(name: &str, line: &str) {
    let result = String::from_utf8(result_line("\"original\"")).unwrap();
    let result = result.trim_end().to_owned();
    let (_ctx, seed) = replay(name, &[result, line.into()], false);
    let evidence = seed.evidence().observation;
    assert!(evidence.observation_gap, "{name}");
    assert!(
        evidence.result.is_some(),
        "{name}: first result witness retained"
    );
    let text = seed.status_text().unwrap();
    assert_eq!(status(&seed).as_deref(), Some("completed"), "{name}");
    assert!(!text.contains("\"failure_diagnostic\":{"), "{text}");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pinned_metadata_replay_preserves_result_and_summary() {
    require_case(
        "task_runtime::tests::writer_metadata_cases::pinned_metadata_replay_preserves_result_and_summary",
    );
    let _serial = serial_case();

    let lines = synthetic_lines();
    let (_whole_ctx, whole) = replay_pinned("metadata-synthetic-whole", &lines, true);
    assert_inert(&whole, "done");
    let (_split_ctx, split) = replay_pinned("metadata-synthetic-split", &lines, false);
    assert_inert(&split, "done");

    let r06: Vec<String> = std::fs::read_to_string(R06)
        .unwrap()
        .lines()
        .map(adapt_session)
        .collect();
    let (_recording_ctx, recording) = replay_pinned("metadata-r06-recording", &r06, false);
    assert_inert(&recording, "hello-from-note");

    let detail = "x".repeat(4096);
    let result = String::from_utf8(result_line("\"done\"")).unwrap();
    let (_bounded_ctx, bounded) = replay(
        "metadata-detail-at-limit",
        &[result.trim_end().to_owned(), valid_detail_line(&detail)],
        false,
    );
    assert_inert(&bounded, "done");

    let r07 = std::fs::read_to_string(R07).unwrap();
    let tail: Vec<String> = r07
        .lines()
        .filter(|line| compact_json(line).contains("\"subtype\":\"task_summary\""))
        .map(adapt_session)
        .collect();
    assert_eq!(tail.len(), 2);
    for (index, line) in tail.iter().enumerate() {
        let result = String::from_utf8(result_line("\"done\"")).unwrap();
        let (_ctx, replay) = replay(
            &format!("metadata-r07-summary-{index}"),
            &[result.trim_end().to_owned(), line.clone()],
            true,
        );
        assert_inert(&replay, "done");
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn strict_metadata_refusals_keep_the_first_result() {
    require_case(
        "task_runtime::tests::writer_metadata_cases::strict_metadata_refusals_keep_the_first_result",
    );
    let _serial = serial_case();
    for (index, line) in rejected_summary_variants().iter().enumerate() {
        check_rejected(&format!("metadata-boundary-{index}"), line);
    }
    for (index, status) in [Some("unknown"), Some("allowed_warning"), None]
        .into_iter()
        .enumerate()
    {
        check_rejected(
            &format!("metadata-rate-refusal-{index}"),
            &rate_status(status),
        );
    }
    check_rejected(
        "metadata-rate-wrong-type",
        &format!(
            "{{\"type\":\"rate_limit_event\",\"session_id\":\"{SESSION}\",\"rate_limit_info\":{{\"status\":false}}}}"
        ),
    );
}
