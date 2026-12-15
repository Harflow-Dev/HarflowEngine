#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_domain::{
    backend::{BackendError, RecordKind},
    ownership::Id,
};
use hf_interfaces::claude_ndjson::{Boundary, Decoder, Limits, Outcome, line_boundary};

const ATTEMPT: &str = "a1b2c3d4e5f60718a1b2c3d4e5f60718";
const RECORDING: &str = include_str!("fixtures/claude_fake_r02_live_single/stdout.jsonl");

fn line(value: &str) -> Vec<u8> {
    let mut bytes = value.as_bytes().to_vec();
    bytes.push(b'\n');
    bytes
}

#[test]
fn pinned_live_recording_is_accepted_without_changing_fixture_decoder() {
    let init = line(
        r#"{"type":"system","subtype":"init","session_id":"fake-session","tools":[{"name":"Read"}]}"#,
    );
    let mut fixture = Decoder::new(Id::new(ATTEMPT.into()).unwrap(), Limits::default()).unwrap();
    assert!(matches!(fixture.feed(&init).outcome, Outcome::Fault(_)));

    let mut production =
        Decoder::new_production(Id::new(ATTEMPT.into()).unwrap(), Limits::default()).unwrap();
    let mut records = 0;
    for source in RECORDING.lines() {
        let fed = production.feed(&line(source));
        assert!(fed.consumed > 0, "{source}");
        match fed.outcome {
            Outcome::Event(batch) => records += batch.len(),
            other => panic!("unexpected recording outcome {other:?}: {source}"),
        }
    }
    assert!(records > 1);
    production.finish().unwrap();
}

#[test]
fn production_boundary_decoder_refuses_unknown_nested_and_out_of_range_events_stickily() {
    let accepted = br#"{"type":"stream_event","event":{"type":"content_block_start","index":127}}"#;
    assert_eq!(line_boundary(accepted), Ok(Boundary::BlockStart(127)));
    assert_eq!(
        line_boundary(
            br#"{"type":"stream_event","event":{"type":"content_block_start","index":128}}"#
        ),
        Err(BackendError::Shape)
    );
    assert_eq!(
        line_boundary(br#"{"type":"stream_event","parent_tool_use_id":"tool-1","event":{"type":"message_start"}}"#),
        Err(BackendError::Unsupported)
    );
    assert_eq!(
        line_boundary(br#"{"type":"stream_event","event":{"type":"future_boundary"}}"#),
        Err(BackendError::Unsupported)
    );

    let mut decoder =
        Decoder::new_production(Id::new(ATTEMPT.into()).unwrap(), Limits::default()).unwrap();
    let malformed = line(
        r#"{"type":"stream_event","event":{"type":"future_boundary"},"session_id":"fake-session"}"#,
    );
    assert!(matches!(
        decoder.feed(&malformed).outcome,
        Outcome::Fault(BackendError::Unsupported)
    ));
    assert_eq!(decoder.feed(b"anything").consumed, 0);
}

#[test]
fn production_mode_does_not_turn_unknown_top_level_events_into_metadata() {
    let mut decoder =
        Decoder::new_production(Id::new(ATTEMPT.into()).unwrap(), Limits::default()).unwrap();
    let unknown = line(r#"{"type":"future_effect","session_id":"fake-session"}"#);
    assert!(matches!(
        decoder.feed(&unknown).outcome,
        Outcome::Fault(BackendError::Unsupported)
    ));
    assert_eq!(decoder.feed(&unknown).consumed, 0);

    let mut current =
        Decoder::new_production(Id::new(ATTEMPT.into()).unwrap(), Limits::default()).unwrap();
    let terminal = line(
        r#"{"type":"result","session_id":"fake-session","subtype":"success","is_error":false}"#,
    );
    let Outcome::Event(records) = current.feed(&terminal).outcome else {
        panic!()
    };
    assert_eq!(records[0].kind, RecordKind::Terminal { failed: false });
}

#[test]
fn root_task_summary_is_production_only_and_background_refuses_it() {
    let summary = line(
        r#"{"type":"system","subtype":"task_summary","session_id":"fake-session","parent_tool_use_id":null,"detail":"Reading note.txt","uuid":"00000000-0000-4000-8000-000000000001"}"#,
    );
    let attempt = || Id::new(ATTEMPT.to_owned()).unwrap();

    let mut fixture = Decoder::new(attempt(), Limits::default()).unwrap();
    assert!(matches!(fixture.feed(&summary).outcome, Outcome::Fault(_)));

    let mut background =
        Decoder::new_production_background(attempt(), Limits::default(), "fake-session").unwrap();
    assert!(matches!(
        background.feed(&summary).outcome,
        Outcome::Fault(_)
    ));

    let mut ordinary = Decoder::new_production(attempt(), Limits::default()).unwrap();
    let init = line(r#"{"type":"system","subtype":"init","session_id":"fake-session","tools":[]}"#);
    assert!(matches!(ordinary.feed(&init).outcome, Outcome::Event(_)));
    let Outcome::Event(records) = ordinary.feed(&summary).outcome else {
        panic!("ordinary matching root summary must be admitted")
    };
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, RecordKind::Metadata);
    assert_eq!(records[0].cli_session, "fake-session");
    assert_eq!(records[0].attempt.as_str(), ATTEMPT);
    assert_eq!(records[0].parent, None);
}

#[test]
fn root_task_summary_identifier_budget_counts_attempt_and_session_utf8_bytes() {
    let limits = Limits {
        max_event_bytes: 40,
        ..Limits::default()
    };
    assert_eq!(ATTEMPT.len() + "éééé".len(), limits.max_event_bytes);
    assert_eq!(ATTEMPT.len() + "ééééx".len(), limits.max_event_bytes + 1);
    let decoder = || Decoder::new_production(Id::new(ATTEMPT.to_owned()).unwrap(), limits).unwrap();
    let line_for = |session: &str| {
        line(&format!(
            "{{\"type\":\"system\",\"subtype\":\"task_summary\",\"session_id\":\"{session}\"}}"
        ))
    };

    let exact = line_for("éééé");
    let mut accepted = decoder();
    assert!(matches!(
        accepted.feed(&exact).outcome,
        Outcome::Event(records) if records.len() == 1 && records[0].kind == RecordKind::Metadata
    ));

    let one_byte_over = line_for("ééééx");
    let mut refused = decoder();
    assert_eq!(
        refused.feed(&one_byte_over).outcome,
        Outcome::Fault(BackendError::Budget)
    );
}

#[test]
fn blank_tail_finalization_is_exact_production_only_and_strict_fallback_remains() {
    let attempt = || Id::new(ATTEMPT.into()).unwrap();
    let mut production = Decoder::new_production(attempt(), Limits::default()).unwrap();
    assert_eq!(production.feed(b"\x1c").consumed, 1);
    assert_eq!(production.feed(b" ").consumed, 1);
    assert!(!production.finish_blank_tail(b" \x1c"));
    assert_eq!(production.pending_bytes(), 2);
    assert!(production.finish_blank_tail(b"\x1c "));
    assert_eq!(production.pending_bytes(), 0);
    assert!(matches!(production.feed(b" ").outcome, Outcome::Closed));

    let mut background =
        Decoder::new_production_background(attempt(), Limits::default(), "s1").unwrap();
    background.feed(b" ");
    assert!(!background.finish_blank_tail(b" "));
    assert_eq!(background.pending_bytes(), 1);
    assert!(matches!(background.finish(), Err(BackendError::Truncated)));

    let mut fixture = Decoder::new(attempt(), Limits::default()).unwrap();
    fixture.feed(b" ");
    assert!(!fixture.finish_blank_tail(b" "));
    assert_eq!(fixture.pending_bytes(), 1);
    assert!(matches!(fixture.finish(), Err(BackendError::Truncated)));

    let mut invalid = Decoder::new_production(attempt(), Limits::default()).unwrap();
    assert_eq!(invalid.feed(&[0xe2, 0x80]).consumed, 2);
    assert!(!invalid.finish_blank_tail(&[0xe2, 0x80]));
    assert_eq!(invalid.pending_bytes(), 2);
    assert!(matches!(invalid.finish(), Err(BackendError::Truncated)));
}
