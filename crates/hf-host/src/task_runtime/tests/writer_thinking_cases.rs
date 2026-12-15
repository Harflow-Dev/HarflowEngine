//! Ordinary thinking telemetry preserves the writer's result and event evidence.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
};
use crate::task_runtime::stream::Stream;
use hf_domain::{
    process::ProcessExit, task_lifecycle::ExecutionObservation, task_runtime::CaptureLoss,
};

const R07: &str = include_str!(
    "../../../../hf-interfaces/tests/fixtures/claude_fake_r07_permission_denied/stdout.jsonl"
);
const ORIGINAL_SESSION: &str = "00000000-0000-4000-8000-000000000001";

fn recording(include: bool, signed: bool) -> Vec<u8> {
    R07.lines()
        .enumerate()
        .filter(|(index, _)| matches!(index + 1, 1 | 22..=67))
        .filter(|(index, _)| signed || index + 1 != 29)
        .filter(|(index, _)| include || !matches!(index + 1, 24 | 27))
        .map(|(_, line)| format!("{}\n", line.replace(ORIGINAL_SESSION, SESSION)))
        .collect::<String>()
        .into_bytes()
}

fn field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!("\"{key}\":\"");
    body.split_once(&marker)?
        .1
        .split_once('"')
        .map(|(value, _)| value)
}

fn check_events(
    stream: &mut Stream,
    observation: &mut ExecutionObservation,
    raw: &[u8],
    split: bool,
) -> Vec<String> {
    let mut events = Vec::new();
    let chunk = if split { 7 } else { raw.len() };
    for part in raw.chunks(chunk) {
        events.extend(stream.consume(part, observation).unwrap());
    }
    assert!(!stream.malformed());
    let mut offset = 0usize;
    let mut expected = Vec::new();
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        let text = std::str::from_utf8(line).unwrap();
        let kind = if text.starts_with(r#"{"type":"system","subtype":"init""#) {
            Some("task_started")
        } else if text.starts_with(r#"{"type":"assistant""#) && text.contains(r#""type":"text""#) {
            Some("assistant_text")
        } else if text.contains(r#""type":"result""#) {
            Some("usage")
        } else {
            None
        };
        if let Some(kind) = kind {
            expected.push((kind, offset, field(text, "timestamp")));
        }
        offset += line.len();
    }
    assert_eq!(events.len(), expected.len());
    assert_eq!(events.len(), 3);
    events
        .iter()
        .zip(expected)
        .map(|(event, (kind, offset, source_ts))| {
            assert_eq!(event.kind, kind);
            let body = std::str::from_utf8(&event.body).unwrap();
            assert!(
                body.contains(&format!("\"raw_offset\":{offset},")),
                "{body}"
            );
            assert_eq!(field(body, "source_ts"), source_ts);
            assert!(
                hf_domain::timestamp::parse_micros(field(body, "observed_at").unwrap()).is_some()
            );
            event.kind.clone()
        })
        .collect()
}

pub(super) struct Replay {
    pub(super) digest: String,
    pub(super) summary: String,
    pub(super) kinds: Vec<String>,
    pub(super) endpoint: u64,
}

fn replay(name: &str, include: bool, split: bool) -> Replay {
    replay_with_signed(name, include, false, split)
}

pub(super) fn replay_with_signed(name: &str, include: bool, signed: bool, split: bool) -> Replay {
    let (ctx, seed) = seeded(name);
    let raw = recording(include, signed);
    let mut stream = Stream::new(&seed.invitation).unwrap();
    let mut observation = ExecutionObservation::default();
    let kinds = check_events(&mut stream, &mut observation, &raw, split);
    let (summary, stream_result) = stream.summary().expect("successful root summary");
    let summary = summary.to_owned();
    let stream_result = stream_result.clone();
    assert_eq!(stream_result.source_end, raw.len() as u64);
    assert!(stream_result.success);

    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    capture_recording(&mut driver, &raw, signed, split);
    assert_eq!(driver.out, raw.len() as u64);
    assert_eq!(std::fs::read(driver.raw_file("stdout.raw")).unwrap(), raw);
    let captured = seed.evidence().observation;
    assert_eq!(captured.stdout_end, raw.len() as u64);
    assert!(!captured.observation_gap, "{name}");
    assert_eq!(captured.result.as_ref(), Some(&stream_result));
    assert_eq!(observation.result.as_ref(), Some(&stream_result));
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let terminal = seed.evidence().observation;
    assert_eq!(terminal.result.as_ref(), Some(&stream_result));
    assert_eq!(terminal.stdout_end, raw.len() as u64);
    assert!(!terminal.observation_gap, "{name}");
    assert_eq!(status(&seed).as_deref(), Some("completed"), "{name}");
    let text = seed.status_text().unwrap();
    assert!(
        text.contains(&format!("\"summary\":\"{summary}\"")),
        "{text}"
    );
    assert!(!text.contains("\"failure_diagnostic\":{"), "{text}");
    seed.assert_never_accepted();
    Replay {
        digest: stream_result.digest.as_str().to_owned(),
        summary,
        kinds,
        endpoint: raw.len() as u64,
    }
}

fn capture_recording(driver: &mut Driver, raw: &[u8], signed: bool, split: bool) {
    if !signed {
        for part in raw.chunks(if split { 127 } else { 8192 }) {
            driver.capture(part);
        }
        return;
    }
    let mut offset = 0;
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        let text = std::str::from_utf8(line).unwrap();
        if text.starts_with(r#"{"type":"assistant""#) && text.contains(r#""type":"thinking""#) {
            for part in raw[..offset].chunks(8192) {
                driver.capture(part);
            }
            for part in line.chunks(if split { 127 } else { line.len() }) {
                driver.capture(part);
            }
            for part in raw[offset + line.len()..].chunks(8192) {
                driver.capture(part);
            }
            return;
        }
        offset += line.len();
    }
    panic!("signed snapshot missing");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pinned_thinking_replay_preserves_result_and_event_projection() {
    require_case(
        "task_runtime::tests::writer_thinking_cases::pinned_thinking_replay_preserves_result_and_event_projection",
    );
    let _serial = serial_case();
    assert_eq!(
        recording(true, false).len() - recording(false, false).len(),
        384
    );
    for split in [false, true] {
        let included = replay(&format!("thinking-included-{split}"), true, split);
        let omitted = replay(&format!("thinking-omitted-{split}"), false, split);
        assert_eq!(included.digest, omitted.digest);
        assert_eq!(included.summary, omitted.summary);
        assert_eq!(included.kinds, omitted.kinds);
        assert_eq!(included.endpoint, omitted.endpoint + 384);
    }
}

fn thinking(session: &str, extra: &str) -> Vec<u8> {
    format!(
        "{{\"type\":\"system\",\"subtype\":\"thinking_tokens\",\"session_id\":\"{session}\",\"estimated_tokens\":0,\"estimated_tokens_delta\":0{extra}}}\n"
    )
    .into_bytes()
}

fn refused_before_result(name: &str, line: &[u8], initialized: bool) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    if initialized {
        driver.capture(&init_line());
    }
    driver.capture(line);
    let rejected = seed.evidence().observation;
    assert!(rejected.observation_gap, "{name}");
    assert!(rejected.result.is_none(), "{name}");
    if !initialized {
        driver.capture(&init_line());
    }
    driver.capture(&result_line("\"later\""));
    let later = seed.evidence().observation;
    assert!(later.observation_gap, "{name}");
    assert!(
        later.result.is_none(),
        "{name}: later result is not admitted"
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

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn invalid_thinking_before_result_marks_gap_and_refuses_later_result() {
    require_case(
        "task_runtime::tests::writer_thinking_cases::invalid_thinking_before_result_marks_gap_and_refuses_later_result",
    );
    let _serial = serial_case();
    for (name, line) in [
        ("thinking-nested", thinking(SESSION, r#","parent_tool_use_id":"tool-1""#)),
        ("thinking-foreign", thinking("foreign-session", "")),
        ("thinking-effect", thinking(SESSION, r#","detail":{"type":"tool_use"}"#)),
        ("thinking-unknown", thinking(SESSION, r#","extra":true"#)),
        ("thinking-null-uuid", thinking(SESSION, r#","uuid":null"#)),
        (
            "thinking-malformed-counter",
            String::from_utf8(thinking(SESSION, ""))
                .unwrap()
                .replace(r#""estimated_tokens":0"#, r#""estimated_tokens":-1"#)
                .into_bytes(),
        ),
        ("thinking-no-session", b"{\"type\":\"system\",\"subtype\":\"thinking_tokens\",\"estimated_tokens\":0,\"estimated_tokens_delta\":0}\n".to_vec()),
    ] {
        refused_before_result(name, &line, true);
    }
    refused_before_result("thinking-before-init", &thinking(SESSION, ""), false);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn late_thinking_keeps_original_witness_but_disqualifies_summary() {
    require_case(
        "task_runtime::tests::writer_thinking_cases::late_thinking_keeps_original_witness_but_disqualifies_summary",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("thinking-after-result");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line("\"original\"")].concat());
    let before = seed.evidence().observation;
    assert!(before.result.is_some());
    assert!(!before.observation_gap);
    driver.capture(&thinking(SESSION, ""));
    let after = seed.evidence().observation;
    assert!(after.observation_gap);
    assert_eq!(after.result, before.result);
    assert_eq!(after.normalized_event_bytes, before.normalized_event_bytes);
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
