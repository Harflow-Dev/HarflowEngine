//! Ordinary signed thinking snapshots retain the existing writer and turn boundaries.
use super::{
    cancel_subprocess::require_case,
    driver::{Driver, SESSION, init_line, result_line},
    harness::WriterConfig,
    serial_case,
    writer_cases::{seeded, status},
    writer_thinking_cases::replay_with_signed,
};
use crate::task_runtime::stream::Stream;
use hf_domain::{
    process::ProcessExit, task_lifecycle::ExecutionObservation, task_runtime::CaptureLoss,
};

fn signed(session: &str) -> Vec<u8> {
    format!(
        r#"{{"type":"assistant","session_id":"{session}","parent_tool_use_id":null,"message":{{"content":[{{"type":"thinking","thinking":"","signature":"opaque"}}]}}}}"#
    )
    .bytes()
    .chain(*b"\n")
    .collect()
}

fn event(kind: &str, index: Option<u64>) -> Vec<u8> {
    let index = index.map_or(String::new(), |i| format!(r#","index":{i}"#));
    format!(
        r#"{{"type":"stream_event","session_id":"{SESSION}","parent_tool_use_id":null,"event":{{"type":"{kind}"{index}}}}}"#
    )
    .bytes()
    .chain(*b"\n")
    .collect()
}

fn open_turn() -> Vec<u8> {
    event("message_start", None)
}

fn open_block(index: u64) -> Vec<u8> {
    event("content_block_start", Some(index))
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn pinned_signed_snapshot_preserves_result_and_event_projection() {
    require_case(
        "task_runtime::tests::writer_signed_thinking_cases::pinned_signed_snapshot_preserves_result_and_event_projection",
    );
    let _serial = serial_case();
    for split in [false, true] {
        let included = replay_with_signed(&format!("signed-included-{split}"), true, true, split);
        let omitted = replay_with_signed(&format!("signed-omitted-{split}"), true, false, split);
        assert_eq!(included.endpoint, omitted.endpoint + 829);
        assert_eq!(included.digest, omitted.digest);
        assert_eq!(included.summary, omitted.summary);
        assert_eq!(included.kinds, omitted.kinds);
    }
}

fn refuse_before_result(name: &str, prefix: &[u8], line: &[u8]) {
    let (ctx, seed) = seeded(name);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    if !prefix.is_empty() {
        driver.capture(prefix);
    }
    let before = seed.evidence().observation;
    assert!(!before.observation_gap, "{name}");
    driver.capture(line);
    let rejected = seed.evidence().observation;
    assert!(rejected.observation_gap, "{name}");
    assert_eq!(
        rejected.normalized_event_bytes, before.normalized_event_bytes,
        "{name}"
    );
    assert!(rejected.result.is_none(), "{name}");
    driver.capture(&result_line(r#""later""#));
    let later = seed.evidence().observation;
    assert!(later.observation_gap, "{name}");
    assert!(later.result.is_none(), "{name}");
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn signed_snapshot_requires_one_open_block_and_matching_session() {
    require_case(
        "task_runtime::tests::writer_signed_thinking_cases::signed_snapshot_requires_one_open_block_and_matching_session",
    );
    let _serial = serial_case();
    let init = init_line();
    let turn = [init.clone(), open_turn()].concat();
    let block = [turn.clone(), open_block(0)].concat();
    let two_blocks = [block.clone(), open_block(1)].concat();
    for (name, prefix, line) in [
        ("signed-before-init", Vec::new(), signed(SESSION)),
        ("signed-no-turn", init, signed(SESSION)),
        ("signed-no-block", turn, signed(SESSION)),
        ("signed-two-blocks", two_blocks, signed(SESSION)),
        ("signed-foreign", block, signed("foreign-session")),
    ] {
        refuse_before_result(name, &prefix, &line);
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn signed_snapshot_after_result_keeps_witness_without_summary_or_events() {
    require_case(
        "task_runtime::tests::writer_signed_thinking_cases::signed_snapshot_after_result_keeps_witness_without_summary_or_events",
    );
    let _serial = serial_case();
    let (ctx, seed) = seeded("signed-after-result");
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    driver.capture(&[init_line(), result_line(r#""original""#)].concat());
    let before = seed.evidence().observation;
    assert!(before.result.is_some() && !before.observation_gap);
    driver.capture(&signed(SESSION));
    let after = seed.evidence().observation;
    assert!(after.observation_gap);
    assert_eq!(after.result, before.result);
    assert_eq!(after.normalized_event_bytes, before.normalized_event_bytes);
    assert_eq!(after.omitted_events, before.omitted_events);
    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    let terminal = seed.evidence().observation;
    assert_eq!(terminal.result, before.result);
    assert!(terminal.observation_gap);
    assert_eq!(status(&seed).as_deref(), Some("completed"));
    let text = seed.status_text().unwrap();
    assert!(text.contains(r#""summary":null"#), "{text}");
    assert!(!text.contains(r#""failure_diagnostic":{"#), "{text}");
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn signed_snapshot_preserves_turn_and_background_refuses_it() {
    require_case(
        "task_runtime::tests::writer_signed_thinking_cases::signed_snapshot_preserves_turn_and_background_refuses_it",
    );
    let _serial = serial_case();
    let (_ctx, seed) = seeded("signed-stream-boundaries");
    let prefix = [init_line(), open_turn(), open_block(0)].concat();
    let mut ordinary = Stream::new(&seed.invitation).unwrap();
    let mut observation = ExecutionObservation::default();
    ordinary.consume(&prefix, &mut observation).unwrap();
    assert!(!ordinary.malformed());
    assert!(ordinary.turn_open);
    assert_eq!(ordinary.blocks, [0]);
    let bytes_before = observation.normalized_event_bytes;
    let seq_before = ordinary.next_seq();
    let events = ordinary
        .consume(&signed(SESSION), &mut observation)
        .unwrap();
    assert!(events.is_empty());
    assert!(!ordinary.malformed());
    assert!(ordinary.turn_open);
    assert_eq!(ordinary.blocks, [0]);
    assert_eq!(ordinary.next_seq(), seq_before);
    assert_eq!(observation.normalized_event_bytes, bytes_before);
    assert!(observation.result.is_none());
    ordinary
        .consume(&event("content_block_stop", Some(0)), &mut observation)
        .unwrap();
    ordinary
        .consume(&event("message_stop", None), &mut observation)
        .unwrap();
    ordinary
        .consume(&result_line(r#""done""#), &mut observation)
        .unwrap();
    assert!(!ordinary.malformed());
    assert!(ordinary.summary().is_some());

    let mut background = Stream::new_background_for_test(&seed.invitation).unwrap();
    let mut observation = ExecutionObservation::default();
    background.consume(&prefix, &mut observation).unwrap();
    assert!(!background.malformed());
    let events = background
        .consume(&signed(SESSION), &mut observation)
        .unwrap();
    assert!(events.is_empty());
    assert!(background.malformed());
    assert!(observation.observation_gap);
}
