#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_domain::{
    backend::{BackendError, RecordKind},
    ownership::Id,
};
use hf_interfaces::claude_ndjson::{Boundary, Decoder, Limits, Outcome, line_boundary};
use serde_json::{Value, json};

const ATTEMPT: &str = "a1b2c3d4e5f60718a1b2c3d4e5f60718";
const SESSION: &str = "session-1";
const R07: &str = include_str!("fixtures/claude_fake_r07_permission_denied/stdout.jsonl");
const MULTIBLOCK: &str = include_str!("fixtures/claude_partial_multiblock/stdout.jsonl");
const LIVE_RESUME: &str = include_str!("fixtures/claude_partial_live_resume/stdout.jsonl");

fn attempt() -> Id {
    Id::new(ATTEMPT.into()).unwrap()
}

fn placeholder(session: &str) -> Value {
    json!({
        "type": "assistant",
        "session_id": session,
        "parent_tool_use_id": null,
        "message": {"content": [{"type": "thinking", "thinking": "", "signature": "opaque"}]}
    })
}

fn feed(decoder: &mut Decoder, body: &str) -> Outcome {
    let framed = format!("{body}\n");
    let mut at = 0;
    loop {
        let part = decoder.feed(&framed.as_bytes()[at..]);
        at += part.consumed;
        if part.outcome != Outcome::NeedMore {
            return part.outcome;
        }
        assert!(part.consumed > 0 && at < framed.len());
    }
}

fn ordinary(body: &str, limits: Limits) -> Outcome {
    feed(
        &mut Decoder::new_production(attempt(), limits).unwrap(),
        body,
    )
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
fn recorded_envelopes_are_ordinary_metadata_only() {
    let session = "00000000-0000-4000-8000-000000000001";
    for (recording, indices) in [
        (R07, &[28][..]),
        (MULTIBLOCK, &[5, 25][..]),
        (LIVE_RESUME, &[4][..]),
    ] {
        let lines: Vec<_> = recording.lines().collect();
        for &index in indices {
            let body = lines[index];
            let value: Value = serde_json::from_str(body).unwrap();
            let actual_session = value["session_id"].as_str().unwrap();
            assert_eq!(line_boundary(body.as_bytes()), Ok(Boundary::SignedThinking));
            metadata(ordinary(body, Limits::default()), actual_session);
            let mut fixture = Decoder::new(attempt(), Limits::default()).unwrap();
            assert!(matches!(feed(&mut fixture, body), Outcome::Fault(_)));
            let mut background =
                Decoder::new_production_background(attempt(), Limits::default(), actual_session)
                    .unwrap();
            assert!(matches!(feed(&mut background, body), Outcome::Fault(_)));
        }
    }
    let lines: Vec<_> = R07.lines().collect();
    assert_eq!(lines[28].len() + 1, 829);
    assert_eq!(
        serde_json::from_str::<Value>(lines[28]).unwrap()["session_id"],
        session
    );
    metadata(
        ordinary(lines[18], Limits::default()),
        "00000000-0000-4000-8000-000000000001",
    );
}

#[test]
fn invalid_envelopes_and_embedded_effects_are_refused() {
    let base = placeholder(SESSION);
    let mut cases = Vec::new();
    for (path, value) in [
        ("/session_id", json!(null)),
        ("/session_id", json!("")),
        ("/session_id", json!("bad\nname")),
        ("/session_id", json!(42)),
        ("/parent_tool_use_id", json!("tool-1")),
        ("/parent_tool_use_id", json!(false)),
        ("/message/content/0/thinking", json!("visible")),
        ("/message/content/0/thinking", json!(null)),
        ("/message/content/0/signature", json!("")),
        ("/message/content/0/signature", json!(null)),
        ("/message/content/0/signature", json!(42)),
        ("/message/content/0/extra", json!(true)),
        ("/message/content/0/extra", json!({"type": "tool_use"})),
        ("/detail", json!({"nested": [{"type": "input_json_delta"}]})),
        ("/tools", json!([{"name": "Read"}])),
        (
            "/message/content",
            json!([
                {"type": "thinking", "thinking": "", "signature": "sig"},
                {"type": "text", "text": "visible"}
            ]),
        ),
        (
            "/message/content",
            json!([
                {"type": "thinking", "thinking": "", "signature": "sig"},
                {"type": "tool_use", "id": "tool-1"}
            ]),
        ),
        (
            "/message/content",
            json!([
                {"type": "thinking", "thinking": "", "signature": "sig"},
                {"type": "thinking", "thinking": "", "signature": "sig"}
            ]),
        ),
        ("/message/content", json!([])),
        ("/message/content", json!({"type": "thinking"})),
    ] {
        let mut case = base.clone();
        if let Some(slot) = case.pointer_mut(path) {
            *slot = value;
        } else {
            let key = path.rsplit('/').next().unwrap();
            let parent = path.rsplit_once('/').unwrap().0;
            case.pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(key.into(), value);
        }
        cases.push(case);
    }
    for path in [
        "/session_id",
        "/message/content/0/signature",
        "/message/content/0/thinking",
    ] {
        let mut case = base.clone();
        let (parent, key) = path.rsplit_once('/').unwrap();
        case.pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        cases.push(case);
    }
    for case in cases {
        assert!(
            matches!(
                ordinary(&case.to_string(), Limits::default()),
                Outcome::Fault(_)
            ),
            "{case}"
        );
    }
}

#[test]
fn signature_is_opaque_and_only_retained_identifiers_count_toward_metadata() {
    let limits = Limits {
        max_event_bytes: ATTEMPT.len() + "éééé".len(),
        ..Limits::default()
    };
    let mut body = placeholder("éééé");
    body["message"]["content"][0]["signature"] = json!("x".repeat(64 * 1024));
    metadata(ordinary(&body.to_string(), limits), "éééé");
    body["session_id"] = json!("ééééx");
    assert_eq!(
        ordinary(&body.to_string(), limits),
        Outcome::Fault(BackendError::Budget)
    );
}

#[test]
fn strict_line_limit_and_json_limits_still_apply() {
    let mut body = placeholder(SESSION);
    let limits = Limits::default();
    body["message"]["content"][0]["signature"] = json!("x".repeat(limits.max_line_bytes));
    assert_eq!(
        ordinary(&body.to_string(), limits),
        Outcome::Fault(BackendError::Budget)
    );
    let small = Limits {
        max_depth: 3,
        ..limits
    };
    assert!(matches!(
        ordinary(&placeholder(SESSION).to_string(), small),
        Outcome::Fault(_)
    ));
    let collection = Limits {
        max_collection_members: 2,
        ..limits
    };
    assert!(matches!(
        ordinary(&placeholder(SESSION).to_string(), collection),
        Outcome::Fault(_)
    ));
    let duplicate = r#"{"type":"assistant","session_id":"session-1","message":{"content":[{"type":"thinking","thinking":"","signature":"a","signature":"b"}]}}"#;
    assert!(matches!(ordinary(duplicate, limits), Outcome::Fault(_)));
}
