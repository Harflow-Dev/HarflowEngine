#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Strict immutable admission of an exact unterminated result.
use hf_domain::{
    backend::{BackendError, RecordKind},
    ownership::Id,
};
use hf_interfaces::claude_ndjson::{Decoder, Limits, Outcome};

fn attempt() -> Id {
    Id::new("a1b2c3d4e5f60718a1b2c3d4e5f60718".into()).unwrap()
}

#[test]
fn exact_result_peek_is_repeatable_and_close_is_bound_to_the_buffer() {
    let mut d = Decoder::new_production(attempt(), Limits::default()).unwrap();
    let result = br#"{"type":"result","session_id":"s1","subtype":"success","is_error":false,"result":"done"}"#;
    for part in result.chunks(7) {
        let feed = d.feed(part);
        assert_eq!(feed.consumed, part.len());
        assert!(matches!(feed.outcome, Outcome::NeedMore));
    }
    assert!(d.peek_eof_result(&result[..result.len() - 1]).is_none());
    assert!(!d.close_eof_result(b"different"));
    assert_eq!(d.pending_bytes(), result.len());
    for _ in 0..2 {
        let records = d.peek_eof_result(result).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].kind, RecordKind::Terminal { failed: false });
        assert_eq!(records[0].cli_session, "s1");
        assert_eq!(records[0].attempt, attempt());
        assert_eq!(d.pending_bytes(), result.len());
    }
    assert!(d.close_eof_result(result));
    assert_eq!(d.pending_bytes(), 0);
    assert!(!d.close_eof_result(result));
    assert!(matches!(d.feed(b"x").outcome, Outcome::Closed));
}

#[test]
fn non_success_non_root_and_non_production_fragments_remain_strict() {
    let lines: &[&[u8]] = &[
        b"",
        b" ",
        b"not json",
        br#"{"type":"result","session_id":"s1","subtype":"error_during_execution","is_error":true}"#,
        br#"{"type":"result","session_id":"s1","subtype":"success","is_error":true}"#,
        br#"{"type":"result","session_id":"s1","subtype":"success","is_error":false,"parent_tool_use_id":"tool"}"#,
        br#"{"type":"assistant","session_id":"s1","message":{"content":[]}}"#,
        br#"{"type":"result","session_id":"s1","subtype":"success","is_error":false,"is_error":false}"#,
    ];
    for &line in lines {
        let mut d = Decoder::new_production(attempt(), Limits::default()).unwrap();
        d.feed(line);
        assert!(d.peek_eof_result(line).is_none(), "{line:?}");
        assert!(!d.close_eof_result(line));
        assert_eq!(d.pending_bytes(), line.len());
        if !line.is_empty() {
            assert!(matches!(d.finish(), Err(BackendError::Truncated)));
        }
    }
    let line = br#"{"type":"result","session_id":"s1","subtype":"success","is_error":false}"#;
    let mut fixture = Decoder::new(attempt(), Limits::default()).unwrap();
    fixture.feed(line);
    assert!(fixture.peek_eof_result(line).is_none());
    let mut background =
        Decoder::new_production_background(attempt(), Limits::default(), "s1").unwrap();
    background.feed(line);
    assert!(background.peek_eof_result(line).is_none());
}
