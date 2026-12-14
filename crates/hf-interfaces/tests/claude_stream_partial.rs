#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Partial-message streaming state and `project` events for streamed text.
mod claude_stream_support;
use claude_stream_support::*;
use hf_application::backend_stream::StreamDecoder;
use hf_domain::stream_observation::StreamAccumulator;
use hf_interfaces::claude_ndjson::ClaudeStreamDecoder;
use serde_json::{Value, json};

/// Decodes and projects one line with an empty accumulator, then commits.
fn project(d: &mut ClaudeStreamDecoder, line: &Value) -> Vec<Value> {
    let decoded = decode(d, line).unwrap();
    let events = d.project(&decoded, &StreamAccumulator::default());
    d.commit();
    events
}
fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}
fn start(id: &str) -> Value {
    stream_event(json!({"type": "message_start", "message": {"id": id}}))
}
fn block_start(index: u64) -> Value {
    stream_event(json!({"type": "content_block_start", "index": index}))
}
fn text_delta(index: u64, text: &str) -> Value {
    stream_event(
        json!({"type": "content_block_delta", "index": index, "delta": {"type": "text_delta", "text": text}}),
    )
}
fn message(id: &str, blocks: Value) -> Value {
    json!({"type": "assistant", "session_id": "s1", "message": {"id": id, "content": blocks}})
}
#[test]
fn streamed_text_carries_the_message_id_and_block_index() {
    let mut d = decoder();
    project(&mut d, &start("m1"));
    project(&mut d, &block_start(2));
    let delta = project(&mut d, &text_delta(2, "he"));
    assert_eq!(
        delta,
        vec![
            json!({"kind": "assistant_delta", "text": "he", "message_id": "m1", "block_index": 2})
        ]
    );
    let events = project(&mut d, &message("m1", json!([text_block("hello")])));
    assert_eq!(
        events,
        vec![
            json!({"kind": "assistant_text", "text": "hello", "message_id": "m1", "block_index": 2})
        ]
    );
}
#[test]
fn assistant_text_drops_what_the_stream_does_not_vouch_for() {
    let mut d = decoder();
    project(&mut d, &start("m1"));
    project(&mut d, &block_start(0));
    // A different message id: neither id nor index.
    let other = project(&mut d, &message("m2", json!([text_block("x")])));
    assert_eq!(other, vec![json!({"kind": "assistant_text", "text": "x"})]);
    // The same id with several blocks: the id, but no index.
    let many = project(
        &mut d,
        &message("m1", json!([text_block("a"), text_block("b")])),
    );
    assert_eq!(many.len(), 2);
    for event in many {
        assert_eq!(event["message_id"], "m1");
        assert!(event.get("block_index").is_none());
    }
    // An empty id never matches.
    let empty = project(&mut d, &message("", json!([text_block("x")])));
    assert!(empty[0].get("message_id").is_none());
}
#[test]
fn message_start_resets_the_block_index() {
    let mut d = decoder();
    project(&mut d, &start("m1"));
    project(&mut d, &block_start(4));
    project(&mut d, &start("m2"));
    let events = project(&mut d, &message("m2", json!([text_block("x")])));
    assert_eq!(events[0]["message_id"], "m2");
    assert!(events[0].get("block_index").is_none());
    let delta = project(&mut d, &text_delta(0, "y"));
    assert_eq!(delta[0]["message_id"], "m2");
}
#[test]
fn message_start_without_a_usable_id_leaves_state_unchanged() {
    let mut d = decoder();
    project(&mut d, &start("m1"));
    project(&mut d, &block_start(3));
    project(
        &mut d,
        &stream_event(json!({"type": "message_start", "message": {"id": ""}})),
    );
    project(
        &mut d,
        &stream_event(json!({"type": "message_start", "message": {"id": 5}})),
    );
    project(&mut d, &stream_event(json!({"type": "message_start"})));
    let events = project(&mut d, &message("m1", json!([text_block("x")])));
    assert_eq!(events[0]["message_id"], "m1");
    assert_eq!(events[0]["block_index"], 3);
}
#[test]
fn stream_state_comes_only_from_main_thread_events() {
    let mut d = decoder();
    project(&mut d, &start("main"));
    project(&mut d, &block_start(1));
    let mut sub_start = start("sub");
    sub_start["parent_tool_use_id"] = json!("toolu_sub");
    project(&mut d, &sub_start);
    let mut sub_block = block_start(9);
    sub_block["parent_tool_use_id"] = json!("toolu_sub");
    project(&mut d, &sub_block);
    let events = project(&mut d, &message("main", json!([text_block("x")])));
    assert_eq!(events[0]["message_id"], "main");
    assert_eq!(events[0]["block_index"], 1);
    let none = project(&mut d, &message("sub", json!([text_block("x")])));
    assert!(none[0].get("message_id").is_none());
}
#[test]
fn deltas_from_subagents_and_non_text_deltas_are_dropped() {
    let mut d = decoder();
    let mut sub = text_delta(0, "x");
    sub["parent_tool_use_id"] = json!("toolu_sub");
    assert!(project(&mut d, &sub).is_empty());
    let json_delta = stream_event(
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{"}}),
    );
    assert!(project(&mut d, &json_delta).is_empty());
    let no_text = stream_event(
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta"}}),
    );
    assert!(project(&mut d, &no_text).is_empty());
    let numeric = stream_event(
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": 5}}),
    );
    assert!(project(&mut d, &numeric).is_empty());
    let stop = stream_event(json!({"type": "content_block_stop", "index": 0}));
    assert!(project(&mut d, &stop).is_empty());
    assert!(project(&mut d, &start("m")).is_empty());
}
#[test]
fn delta_without_a_known_message_omits_the_id() {
    let mut d = decoder();
    let bare = project(&mut d, &text_delta(0, "t"));
    assert_eq!(
        bare,
        vec![json!({"kind": "assistant_delta", "text": "t", "block_index": 0})]
    );
    let empty = project(&mut d, &text_delta(1, ""));
    assert_eq!(
        empty,
        vec![json!({"kind": "assistant_delta", "text": "", "block_index": 1})]
    );
}
#[test]
fn delta_after_a_rolled_back_message_start_has_no_message_id() {
    let mut d = decoder();
    decode(&mut d, &start("m1")).unwrap();
    d.rollback();
    let events = project(&mut d, &text_delta(0, "x"));
    assert!(events[0].get("message_id").is_none());
    decode(&mut d, &start("m1")).unwrap();
    d.commit();
    let events = project(&mut d, &text_delta(0, "x"));
    assert_eq!(events[0]["message_id"], "m1");
}
#[test]
fn undecided_line_is_dropped_by_the_next_decode_before_projection() {
    let mut d = decoder();
    commit(&mut d, &start("m1"));
    let decoded = decode(&mut d, &block_start(6)).unwrap();
    assert!(
        d.project(&decoded, &StreamAccumulator::default())
            .is_empty()
    );
    // The block start above was never committed, so the next decode starts without its index.
    let line = decode(&mut d, &message("m1", json!([text_block("x")]))).unwrap();
    let events = d.project(&line, &StreamAccumulator::default());
    assert_eq!(events[0]["message_id"], "m1");
    assert!(events[0].get("block_index").is_none());
}
