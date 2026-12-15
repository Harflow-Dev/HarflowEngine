#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_domain::{backend::BackendError, ownership::Id, stream_observation::DiagnosticSource};
use hf_interfaces::claude_ndjson::{Decoder, Limits, Outcome};

const ATTEMPT: &str = "a1b2c3d4e5f60718a1b2c3d4e5f60718";
const SESSION: &str = "fixture-bound-session";

fn fixture_error(name: &str) -> Vec<u8> {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/claude_stream_synthetic/"
    );
    let text = std::fs::read_to_string(format!("{root}{name}/stdout.jsonl")).unwrap();
    let mut lines = text.lines();
    lines.next().unwrap();
    lines.next().unwrap().as_bytes().to_vec()
}

fn decode(line: &[u8]) -> Outcome {
    let mut decoder =
        Decoder::new_production(Id::new(ATTEMPT.into()).unwrap(), Limits::default()).unwrap();
    let mut framed = line.to_vec();
    if framed.last() != Some(&b'\n') {
        framed.push(b'\n');
    }
    decoder.feed(&framed).outcome
}

#[test]
fn ordinary_production_recognizes_the_five_pinned_sessionless_quota_errors() {
    for name in [
        "error_envelope_429",
        "error_envelope_bool_status",
        "error_envelope_data_reset",
        "error_envelope_reset_null",
        "error_envelope_usage",
    ] {
        let line = fixture_error(name);
        let Outcome::QuotaError {
            diagnostic,
            session,
        } = decode(&line)
        else {
            panic!("{name} was not recognized as a quota error")
        };
        assert_eq!(session, None, "{name}");
        assert_eq!(diagnostic.category, "usage_limit", "{name}");
        assert_eq!(
            diagnostic.source,
            DiagnosticSource::Stream("stream:error"),
            "{name}"
        );
        match name {
            "error_envelope_429" => assert_eq!(diagnostic.reset_at, None),
            "error_envelope_bool_status" => assert_eq!(diagnostic.reset_at, None),
            "error_envelope_data_reset" => assert!(diagnostic.reset_at.is_some()),
            "error_envelope_reset_null" => assert_eq!(diagnostic.reset_at, None),
            "error_envelope_usage" => assert!(diagnostic.reset_at.is_some()),
            _ => unreachable!(),
        }
    }
}

#[test]
fn strict_session_rules_and_negative_or_effect_bearing_errors_are_preserved() {
    for name in [
        "error_envelope_401",
        "error_envelope_503",
        "error_envelope_other",
    ] {
        assert!(
            matches!(decode(&fixture_error(name)), Outcome::Fault(_)),
            "{name}"
        );
    }

    let with_session = br#"{"type":"error","session_id":"fixture-bound-session","error":{"type":"rate_limit_error","status":429}}"#;
    let Outcome::QuotaError { session, .. } = decode(with_session) else {
        panic!("matching session was refused")
    };
    assert_eq!(session.as_deref(), Some(SESSION));

    for invalid in [
        br#"{"type":"error","session_id":null,"error":{"type":"rate_limit_error","status":429}}"#.as_slice(),
        br#"{"type":"error","parent_tool_use_id":"tool-1","error":{"type":"rate_limit_error","status":429}}"#,
        br#"{"type":"error","session_id":"fixture-bound-session","error":{"type":"rate_limit_error","status":429},"content":[{"type":"tool_use","id":"x"}]}"#,
        br#"{"type":"error","session_id":"fixture-bound-session","error":{"type":"rate_limit_error","status":429,"data":{"content":[{"type":"tool_use","id":"x"}]}}}"#,
    ] {
        assert!(matches!(decode(invalid), Outcome::Fault(BackendError::Shape | BackendError::Unsupported | BackendError::Session)));
    }

    let Outcome::QuotaError { session, .. } = decode(
        br#"{"type":"error","session_id":"foreign","error":{"type":"rate_limit_error","status":429}}"#,
    ) else {
        panic!("decoder must preserve an explicit session for the host to compare")
    };
    assert_eq!(session.as_deref(), Some("foreign"));

    let mut fixture = Decoder::new(Id::new(ATTEMPT.into()).unwrap(), Limits::default()).unwrap();
    let mut framed = with_session.to_vec();
    framed.push(b'\n');
    assert!(matches!(fixture.feed(&framed).outcome, Outcome::Fault(_)));
}
