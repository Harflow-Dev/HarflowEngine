#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use hf_domain::{
    backend::{BackendError, RecordKind},
    ownership::Id,
};
use hf_interfaces::claude_ndjson::{Boundary, Decoder, Limits, Outcome, line_boundary};
use serde_json::{Value, json};

const R07: &str = include_str!("fixtures/claude_fake_r07_permission_denied/stdout.jsonl");
const SESSION: &str = "00000000-0000-4000-8000-000000000001";
const TOOL: &str = "toolu_SCRUBBED0002";
const ATTEMPT: &str = "a1b2c3d4e5f60718a1b2c3d4e5f60718";

fn attempt() -> Id {
    Id::new(ATTEMPT.into()).unwrap()
}

fn recorded() -> &'static str {
    R07.lines().nth(18).unwrap()
}

fn decode(body: &str, limits: Limits) -> Outcome {
    let mut decoder = Decoder::new_production(attempt(), limits).unwrap();
    decoder.feed(format!("{body}\n").as_bytes()).outcome
}

fn refused(value: &Value) {
    assert!(
        matches!(
            decode(&value.to_string(), Limits::default()),
            Outcome::Fault(_)
        ),
        "{value}"
    );
}

#[test]
fn pinned_frame_is_ordinary_metadata_and_private_boundary_only() {
    let line = recorded();
    assert_eq!(line.len() + 1, 432);
    assert_eq!(
        R07.lines().take(18).map(|l| l.len() + 1).sum::<usize>(),
        6465
    );
    assert_eq!(
        line_boundary(line.as_bytes()),
        Ok(Boundary::PermissionDenied(TOOL.into()))
    );
    let value: Value = serde_json::from_str(line).unwrap();
    assert_eq!(value["decision_reason_type"], "workingDir");
    assert_eq!(
        value["decision_reason"],
        "Path is outside allowed working directories"
    );
    assert_eq!(
        value["message"],
        "Claude requested permissions to read from /workspace/recordings/work/outside/other.txt, but you haven't granted it yet."
    );
    assert_eq!(value["tool_name"], "Read");
    assert_eq!(value["tool_use_id"], TOOL);
    assert_eq!(value["uuid"], "00000000-0000-4000-8000-000000000020");
    for parent in [false, true] {
        let mut frame = value.clone();
        if parent {
            frame["parent_tool_use_id"] = Value::Null;
        }
        let body = frame.to_string();
        let Outcome::Event(records) = decode(&body, Limits::default()) else {
            panic!("ordinary permission frame refused");
        };
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].kind, RecordKind::Metadata);
        assert_eq!(records[0].cli_session, SESSION);
        assert_eq!(records[0].attempt, attempt());
        assert_eq!(records[0].parent, None);
        let framed = format!("{body}\n");
        let mut fixture = Decoder::new(attempt(), Limits::default()).unwrap();
        let mut background =
            Decoder::new_production_background(attempt(), Limits::default(), SESSION).unwrap();
        assert!(matches!(
            fixture.feed(framed.as_bytes()).outcome,
            Outcome::Fault(_)
        ));
        assert!(matches!(
            background.feed(framed.as_bytes()).outcome,
            Outcome::Fault(_)
        ));
    }
}

#[test]
fn required_fields_and_closed_envelope_are_strict() {
    let base: Value = serde_json::from_str(recorded()).unwrap();
    for key in [
        "type",
        "subtype",
        "session_id",
        "uuid",
        "tool_use_id",
        "tool_name",
        "decision_reason_type",
        "decision_reason",
        "message",
    ] {
        let mut case = base.clone();
        case.as_object_mut().unwrap().remove(key);
        refused(&case);
    }
    for (key, invalid) in [
        ("type", json!("unknown")),
        ("subtype", json!("unknown")),
        ("session_id", json!(null)),
        ("session_id", json!("")),
        ("session_id", json!("bad\n")),
        ("session_id", json!("x".repeat(257))),
        ("uuid", json!(null)),
        ("uuid", json!("00000000000040008000000000000020")),
        ("uuid", json!("00000000-0000-4000-8000-00000000000z")),
        ("tool_use_id", json!(null)),
        ("tool_use_id", json!("")),
        ("tool_use_id", json!("bad\n")),
        ("tool_use_id", json!("x".repeat(257))),
        ("tool_name", json!(false)),
        ("tool_name", json!("")),
        ("tool_name", json!("x".repeat(257))),
        ("decision_reason_type", json!("unknown")),
        ("decision_reason_type", json!(null)),
        ("decision_reason", json!(null)),
        ("message", json!({"type":"tool_use"})),
        ("parent_tool_use_id", json!("child")),
        ("parent_tool_use_id", json!(false)),
        ("extra", json!(true)),
        ("extra", json!({"nested":[{"type":"tool_use"}]})),
        ("tools", json!(["Read"])),
    ] {
        let mut case = base.clone();
        case[key] = invalid;
        refused(&case);
    }
}

#[test]
fn strict_json_line_and_metadata_budgets_apply() {
    let line = recorded();
    let limits = Limits {
        max_event_bytes: SESSION.len() + ATTEMPT.len(),
        ..Limits::default()
    };
    assert!(matches!(decode(line, limits), Outcome::Event(_)));
    let limits = Limits {
        max_event_bytes: limits.max_event_bytes - 1,
        ..limits
    };
    assert_eq!(decode(line, limits), Outcome::Fault(BackendError::Budget));
    let limits = Limits {
        max_line_bytes: 430,
        ..Limits::default()
    };
    assert!(matches!(decode(line, limits), Outcome::Fault(_)));
    let duplicate = line.replacen("\"message\":", "\"message\":null,\"message\":", 1);
    assert!(matches!(
        decode(&duplicate, Limits::default()),
        Outcome::Fault(_)
    ));
    let limits = Limits {
        max_collection_members: 8,
        ..Limits::default()
    };
    assert!(matches!(decode(line, limits), Outcome::Fault(_)));
}
