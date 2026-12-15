#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_domain::{
    backend::{BackendError, RecordKind},
    ownership::Id,
};
use hf_interfaces::claude_ndjson::{Decoder, Limits, Outcome};

const ATTEMPT: &str = "a1b2c3d4e5f60718a1b2c3d4e5f60718";
const SESSION: &str = "session-1";
const R07: &str = include_str!("fixtures/claude_fake_r07_permission_denied/stdout.jsonl");

fn attempt() -> Id {
    Id::new(ATTEMPT.into()).unwrap()
}

fn frame(body: &str) -> Vec<u8> {
    format!("{body}\n").into_bytes()
}

fn thinking(session: &str, count: &str, delta: &str, extra: &str) -> String {
    format!(
        r#"{{"type":"system","subtype":"thinking_tokens","session_id":"{session}","estimated_tokens":{count},"estimated_tokens_delta":{delta}{extra}}}"#
    )
}

fn ordinary(body: &str, limits: Limits) -> Outcome {
    let mut decoder = Decoder::new_production(attempt(), limits).unwrap();
    decoder.feed(&frame(body)).outcome
}

fn metadata(outcome: Outcome, session: &str) {
    let Outcome::Event(records) = outcome else {
        panic!("expected metadata, got {outcome:?}");
    };
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, RecordKind::Metadata);
    assert_eq!(records[0].cli_session, session);
    assert_eq!(records[0].attempt, attempt());
    assert_eq!(records[0].parent, None);
}

#[test]
fn pinned_thinking_records_keep_background_and_fixture_boundaries() {
    let lines: Vec<_> = R07.lines().collect();
    let session = "00000000-0000-4000-8000-000000000001";
    for index in [23, 26] {
        let body = lines[index];
        assert!(body.contains(r#""subtype":"thinking_tokens""#));
        assert!(body.contains(r#""estimated_tokens":0,"estimated_tokens_delta":0"#));
        metadata(ordinary(body, Limits::default()), session);

        let mut background =
            Decoder::new_production_background(attempt(), Limits::default(), session).unwrap();
        assert_eq!(
            background.feed(&frame(body)).outcome,
            Outcome::BackgroundInventory
        );
        let mut fixture = Decoder::new(attempt(), Limits::default()).unwrap();
        assert!(matches!(
            fixture.feed(&frame(body)).outcome,
            Outcome::Fault(_)
        ));
    }
    for index in [18, 28] {
        assert!(matches!(
            ordinary(lines[index], Limits::default()),
            Outcome::Fault(_)
        ));
    }
}

#[test]
fn counters_are_exact_bounded_json_integers() {
    for value in ["0", "1000000000"] {
        for body in [
            thinking(SESSION, value, "0", ""),
            thinking(SESSION, "0", value, ""),
        ] {
            metadata(ordinary(&body, Limits::default()), SESSION);
        }
    }
    for value in [
        "1000000001",
        "-1",
        "-0",
        "1.0",
        "1e0",
        "18446744073709551616",
        r#""1""#,
        "true",
        "null",
    ] {
        for body in [
            thinking(SESSION, value, "0", ""),
            thinking(SESSION, "0", value, ""),
        ] {
            assert!(
                matches!(ordinary(&body, Limits::default()), Outcome::Fault(_)),
                "{body}"
            );
        }
    }
    for key in ["estimated_tokens", "estimated_tokens_delta"] {
        let mut body: serde_json::Value =
            serde_json::from_str(&thinking(SESSION, "0", "0", "")).unwrap();
        body.as_object_mut().unwrap().remove(key);
        assert!(matches!(
            ordinary(&body.to_string(), Limits::default()),
            Outcome::Fault(_)
        ));
    }
}

#[test]
fn root_envelope_is_closed_and_uuid_and_effects_are_checked() {
    for extra in [
        "",
        r#","parent_tool_use_id":null"#,
        r#","uuid":"ABCDEF01-2345-6789-ABCD-EF0123456789""#,
    ] {
        metadata(
            ordinary(&thinking(SESSION, "7", "3", extra), Limits::default()),
            SESSION,
        );
    }
    for extra in [
        r#","parent_tool_use_id":"tool-1""#,
        r#","parent_tool_use_id":false"#,
        r#","uuid":null"#,
        r#","uuid":"00000000000040008000000000000001""#,
        r#","uuid":"00000000-0000-4000-8000-00000000000z""#,
        r#","extra":true"#,
        r#","detail":{"type":"tool_use"}"#,
        r#","tools":[{"name":"Read"}]"#,
        r#","estimated_tokens":0"#,
    ] {
        let body = thinking(SESSION, "0", "0", extra);
        assert!(
            matches!(ordinary(&body, Limits::default()), Outcome::Fault(_)),
            "{body}"
        );
    }
    for session in ["", "bad\\nname"] {
        assert!(matches!(
            ordinary(&thinking(session, "0", "0", ""), Limits::default()),
            Outcome::Fault(_)
        ));
    }
    for body in [
        r#"{"type":"system","subtype":"thinking_tokens","estimated_tokens":0,"estimated_tokens_delta":0}"#.to_owned(),
        r#"{"type":"system","subtype":"thinking_tokens","session_id":null,"estimated_tokens":0,"estimated_tokens_delta":0}"#.to_owned(),
    ] {
        assert!(matches!(ordinary(&body, Limits::default()), Outcome::Fault(_)));
    }
}

#[test]
fn metadata_budget_counts_utf8_session_and_attempt_exactly() {
    let limits = Limits {
        max_event_bytes: ATTEMPT.len() + "éééé".len(),
        ..Limits::default()
    };
    metadata(ordinary(&thinking("éééé", "0", "0", ""), limits), "éééé");
    assert_eq!(
        ordinary(&thinking("ééééx", "0", "0", ""), limits),
        Outcome::Fault(BackendError::Budget)
    );
}
