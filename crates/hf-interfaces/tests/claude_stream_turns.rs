#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Result-line limits, turn activity and stream boundaries of `ClaudeStreamDecoder::decode`.
mod claude_stream_support;
use claude_stream_support::*;
use hf_application::backend_stream::{LineFault, StreamDecoder};
use hf_domain::stream_observation::StreamRecord;
use hf_interfaces::claude_ndjson::Boundary;
use serde_json::json;

#[test]
fn second_result_line_is_malformed_and_rollback_keeps_state() {
    let mut d = decoder();
    commit(&mut d, &init("2.1.310"));
    let first = result(json!({"permission_denials": [{"tool_use_id": "t1"}]}));
    commit(&mut d, &first);
    assert_eq!(d.classified_denials(&[]).len(), 1);
    assert_eq!(
        decode(&mut d, &result(json!({}))).unwrap_err(),
        LineFault::Malformed
    );
    d.rollback();
    assert_eq!(d.claude_code_version(), Some("2.1.310"));
    assert_eq!(d.classified_denials(&[]).len(), 1);
    // A later non-result line still decodes, and a result is still refused.
    assert!(decode(&mut d, &assistant(json!([]))).is_ok());
    d.commit();
    assert_eq!(
        decode(&mut d, &result(json!({}))).unwrap_err(),
        LineFault::Malformed
    );
}
#[test]
fn uncommitted_result_does_not_count_against_the_next_decode() {
    let mut d = decoder();
    assert!(decode(&mut d, &result(json!({}))).is_ok());
    d.rollback();
    assert!(decode(&mut d, &result(json!({}))).is_ok());
    d.commit();
    assert!(decode(&mut d, &result(json!({}))).is_err());
}
#[test]
fn result_check_applies_only_to_type_result() {
    let mut d = decoder();
    commit(&mut d, &result(json!({})));
    assert!(decode(&mut d, &json!({"type": "mystery"})).is_ok());
    assert!(decode(&mut d, &json!({"type": "results"})).is_ok());
}
#[test]
fn main_thread_lines_give_turn_activity_and_subagent_lines_do_not() {
    let main = assistant(json!([{"type": "text", "text": "x"}]));
    assert_eq!(
        facts(&main),
        vec![
            StreamRecord::Session("s1".into()),
            StreamRecord::TurnActivity
        ]
    );
    let mut sub = main.clone();
    sub["parent_tool_use_id"] = json!("toolu_sub");
    assert_eq!(facts(&sub), vec![StreamRecord::Session("s1".into())]);
    let mut null_parent = main.clone();
    null_parent["parent_tool_use_id"] = json!(null);
    assert_eq!(facts(&null_parent).len(), 2);
    let user_line = user(json!([{"type": "text", "text": "x"}]));
    assert!(facts(&user_line).contains(&StreamRecord::TurnActivity));
    let mut user_sub = user_line;
    user_sub["parent_tool_use_id"] = json!("toolu_sub");
    assert!(!facts(&user_sub).contains(&StreamRecord::TurnActivity));
    let event = stream_event(json!({"type": "message_start", "message": {"id": "m1"}}));
    assert!(facts(&event).contains(&StreamRecord::TurnActivity));
    let mut sub_event = event;
    sub_event["parent_tool_use_id"] = json!("toolu_sub");
    assert!(!facts(&sub_event).contains(&StreamRecord::TurnActivity));
}
#[test]
fn session_fact_needs_a_non_empty_string() {
    for (value, expect) in [
        (json!("abc"), true),
        (json!(""), false),
        (json!(5), false),
        (json!(null), false),
    ] {
        let line = json!({"type": "mystery", "session_id": value});
        let has_session = facts(&line)
            .iter()
            .any(|r| matches!(r, StreamRecord::Session(_)));
        assert_eq!(has_session, expect, "{line}");
    }
}
#[test]
fn boundaries_follow_main_thread_stream_events() {
    let boundary = |inner| {
        decode(&mut decoder(), &stream_event(inner))
            .unwrap()
            .boundary
    };
    assert_eq!(boundary(json!({"type": "message_start"})), Boundary::Start);
    assert_eq!(boundary(json!({"type": "message_stop"})), Boundary::Stop);
    assert_eq!(
        boundary(json!({"type": "message_delta"})),
        Boundary::MessageDelta
    );
    assert_eq!(
        boundary(json!({"type": "content_block_start", "index": 0})),
        Boundary::BlockStart(0)
    );
    assert_eq!(
        boundary(json!({"type": "content_block_stop", "index": 127})),
        Boundary::BlockStop(127)
    );
    assert_eq!(
        boundary(json!({"type": "content_block_delta", "index": 5})),
        Boundary::Delta(5)
    );
    assert_eq!(boundary(json!({"type": "ping"})), Boundary::None);
    assert_eq!(boundary(json!({"type": 5})), Boundary::None);
    assert_eq!(boundary(json!({})), Boundary::None);
}
#[test]
fn boundary_with_a_bad_index_is_malformed() {
    for inner in [
        json!({"type": "content_block_start"}),
        json!({"type": "content_block_start", "index": -1}),
        json!({"type": "content_block_start", "index": 128}),
        json!({"type": "content_block_stop", "index": "1"}),
        json!({"type": "content_block_delta", "index": 1.5}),
    ] {
        assert_eq!(
            fault(&stream_event(inner.clone())),
            LineFault::Malformed,
            "{inner}"
        );
    }
}
#[test]
fn subagent_stream_events_carry_no_boundary_and_no_validation() {
    let mut line = stream_event(json!({"type": "content_block_start"}));
    line["parent_tool_use_id"] = json!("toolu_sub");
    let decoded = decode(&mut decoder(), &line).unwrap();
    assert_eq!(decoded.boundary, Boundary::None);
    assert!(!decoded.stream.contains(&StreamRecord::TurnActivity));
}
#[test]
fn non_stream_event_lines_have_no_boundary() {
    let decoded = decode(&mut decoder(), &assistant(json!([]))).unwrap();
    assert_eq!(decoded.boundary, Boundary::None);
}
