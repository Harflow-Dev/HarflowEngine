#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `ClaudeStreamDecoder::project`: monitor event fields for one decoded line.
mod claude_stream_support;
use claude_stream_support::*;
use hf_application::backend_stream::StreamDecoder;
use hf_domain::stream_observation::{
    JsonText, ResultClass, ResultFacts, StreamAccumulator, StreamRecord, TerminalResult, UsageDelta,
};
use hf_interfaces::claude_ndjson::ClaudeStreamDecoder;
use serde_json::{Value, json};

/// Decodes and projects one line with an empty accumulator, then commits.
fn project(d: &mut ClaudeStreamDecoder, line: &Value) -> Vec<Value> {
    let decoded = decode(d, line).unwrap();
    let events = d.project(&decoded, &StreamAccumulator::default());
    d.commit();
    events
}
fn once(line: &Value) -> Vec<Value> {
    project(&mut decoder(), line)
}
fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}
fn tool_call_event(name: &str, input: Value) -> Value {
    let line = assistant(json!([{"type": "tool_use", "id": "t", "name": name, "input": input}]));
    once(&line).remove(0)
}

#[test]
fn assistant_text_and_tool_use_become_events() {
    let line = assistant(json!([
        text_block("hello"),
        {"type": "thinking", "thinking": "x"},
        {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls", "cwd": "/w"}},
    ]));
    let events = once(&line);
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0],
        json!({"kind": "assistant_text", "text": "hello"})
    );
    assert_eq!(events[1]["kind"], "tool_call");
    assert_eq!(events[1]["category"], "shell");
    assert_eq!(events[1]["command"], "ls");
    assert_eq!(events[1]["cwd"], "/w");
}
#[test]
fn timestamp_is_taken_only_when_a_non_empty_string() {
    let mut line = assistant(json!([text_block("x")]));
    line["timestamp"] = json!("2026-01-01T00:00:00Z");
    assert_eq!(once(&line)[0]["source_ts"], "2026-01-01T00:00:00Z");
    for ts in [json!(""), json!(5), json!(null)] {
        line["timestamp"] = ts;
        assert!(once(&line)[0].get("source_ts").is_none());
    }
}
#[test]
fn tool_categories() {
    let rows = [
        ("Read", "read"),
        ("NotebookRead", "read"),
        ("Grep", "search"),
        ("Glob", "search"),
        ("LS", "search"),
        ("Edit", "edit"),
        ("MultiEdit", "edit"),
        ("NotebookEdit", "edit"),
        ("Write", "write"),
        ("Bash", "shell"),
        ("BashOutput", "shell"),
        ("KillShell", "shell"),
        ("KillBash", "shell"),
        ("WebFetch", "web"),
        ("WebSearch", "web"),
        ("mcp__srv__tool", "mcp"),
        ("mcp__", "mcp"),
        ("Task", "other"),
        ("read", "other"),
        ("", "other"),
    ];
    for (name, category) in rows {
        assert_eq!(
            tool_call_event(name, json!({}))["category"],
            category,
            "{name}"
        );
    }
    let nameless = assistant(json!([{"type": "tool_use", "id": "t", "input": {}}]));
    let event = once(&nameless).remove(0);
    assert_eq!(event["category"], "other");
    assert_eq!(event["tool"], "");
}
#[test]
fn tool_call_path_precedence_and_command() {
    let call = |input: Value| tool_call_event("Read", input);
    assert_eq!(call(json!({"file_path": "/a", "path": "/b"}))["path"], "/a");
    assert_eq!(
        call(json!({"file_path": "", "notebook_path": "/n", "path": "/b"}))["path"],
        "/n"
    );
    assert_eq!(call(json!({"path": "/b"}))["path"], "/b");
    assert!(
        call(json!({"file_path": 5, "path": ""}))
            .get("path")
            .is_none()
    );
    assert!(call(json!({})).get("path").is_none());
    assert_eq!(call(json!({"command": "ls"}))["command"], "ls");
    assert!(call(json!({"command": ""})).get("command").is_none());
    assert!(call(json!({"command": ["ls"]})).get("command").is_none());
    assert_eq!(call(json!("raw"))["input_preview"], "raw");
}
#[test]
fn edit_events_carry_old_and_new_only_for_the_edit_tool() {
    let input = json!({"file_path": "/f", "old_string": "a", "new_string": "b"});
    assert_eq!(
        tool_call_event("Edit", input.clone())["edit"],
        json!({"old": "a", "new": "b"})
    );
    assert!(
        tool_call_event("MultiEdit", input.clone())
            .get("edit")
            .is_none()
    );
    assert!(tool_call_event("Write", input).get("edit").is_none());
    assert!(
        tool_call_event("Edit", json!({"old_string": "a"}))
            .get("edit")
            .is_none()
    );
    let mixed = json!({"old_string": "a", "new_string": 5});
    assert!(tool_call_event("Edit", mixed).get("edit").is_none());
    let empty = tool_call_event("Edit", json!({"old_string": "", "new_string": ""}));
    assert_eq!(empty["edit"], json!({"old": "", "new": ""}));
    let big = "é".repeat(5000);
    let long = tool_call_event("Edit", json!({"old_string": big, "new_string": big}));
    assert_eq!(long["edit"]["old"].as_str().unwrap().len(), 8 * 1024);
    assert_eq!(long["edit"]["new"].as_str().unwrap().len(), 8 * 1024);
}
#[test]
fn assistant_message_without_array_content_gives_nothing() {
    for content in [json!("text"), json!(null), json!({"type": "text"})] {
        assert!(once(&assistant(content)).is_empty());
    }
    assert!(once(&assistant(json!([]))).is_empty());
    let blocks = assistant(json!(["str", 5, null, {"type": "text"}, {"type": "text", "text": 1}]));
    assert!(once(&blocks).is_empty());
}
#[test]
fn subagent_assistant_text_is_hidden_but_tool_calls_are_kept() {
    let mut line = assistant(json!([
        text_block("sub"),
        {"type": "tool_use", "id": "t", "name": "Read", "input": {}},
    ]));
    line["parent_tool_use_id"] = json!("toolu_sub");
    let events = once(&line);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], "tool_call");
}
#[test]
fn user_string_content_is_an_initial_user_message() {
    let line = json!({"type": "user", "session_id": "s1", "message": {"content": "do it"}});
    assert_eq!(
        once(&line),
        vec![json!({"kind": "user_message", "text": "do it", "source": "initial"})]
    );
    let mut synthetic = line.clone();
    synthetic["isSynthetic"] = json!(true);
    assert!(once(&synthetic).is_empty());
    let mut falsy = line.clone();
    falsy["isSynthetic"] = json!(0);
    assert_eq!(once(&falsy).len(), 1);
    let mut sub = line;
    sub["parent_tool_use_id"] = json!("toolu_sub");
    assert!(once(&sub).is_empty());
}
#[test]
fn user_blocks_give_results_and_text() {
    let line = user(json!([
        {"type": "tool_result", "tool_use_id": "t1", "content": "out"},
        {"type": "tool_result", "tool_use_id": "t2", "is_error": true,
         "content": [{"type": "text", "text": "bad "}, {"type": "text", "text": "thing"}]},
        text_block("note"),
        {"type": "image"},
    ]));
    let events = once(&line);
    assert_eq!(events.len(), 3);
    assert_eq!(
        events[0],
        json!({"kind": "tool_result", "call_id": "t1", "ok": true, "output_tail": "out"})
    );
    assert_eq!(events[1]["ok"], false);
    assert_eq!(events[1]["output_tail"], "bad thing");
    assert_eq!(
        events[2],
        json!({"kind": "user_message", "text": "note", "source": "initial"})
    );
}
#[test]
fn hidden_user_lines_keep_tool_results_only() {
    let blocks = json!([
        {"type": "tool_result", "tool_use_id": "t1", "content": "out"},
        text_block("note"),
    ]);
    let mut synthetic = user(blocks.clone());
    synthetic["isSynthetic"] = json!(true);
    let mut sub = user(blocks);
    sub["parent_tool_use_id"] = json!("toolu_sub");
    for line in [synthetic, sub] {
        let events = once(&line);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["kind"], "tool_result");
    }
}
#[test]
fn tool_result_content_forms() {
    let out = |content: Value| {
        let line = user(json!([{"type": "tool_result", "tool_use_id": "t", "content": content}]));
        once(&line)[0]["output_tail"].clone()
    };
    assert_eq!(out(json!("plain")), "plain");
    assert_eq!(out(json!(null)), "");
    assert_eq!(out(json!([])), "");
    assert_eq!(out(json!([{"type": "image"}])), "");
    assert_eq!(out(json!(0)), "");
    assert_eq!(out(json!(7)), "7");
    assert_eq!(out(json!({"a": "é"})), r#"{"a": "é"}"#);
}
#[test]
fn result_line_projects_a_usage_event_from_the_accumulator() {
    let mut acc = StreamAccumulator::default();
    acc.apply(StreamRecord::Result(ResultFacts {
        terminal: TerminalResult {
            subtype: "success".into(),
            is_error: false,
            class: ResultClass::Success,
        },
        summary: None,
        num_turns: Some(2),
        cost: Some(0.5),
        usage: Some(UsageDelta {
            tokens: vec![("input_tokens", 3)],
            other: vec![("service_tier".into(), JsonText("\"standard\"".into()))],
        }),
        denial_ids: vec![],
    }));
    let mut d = decoder();
    let mut line = result(json!({}));
    line["timestamp"] = json!("2026-01-01T00:00:00Z");
    let decoded = decode(&mut d, &line).unwrap();
    let events = d.project(&decoded, &acc);
    assert_eq!(
        events,
        vec![json!({
            "kind": "usage", "usage": {"input_tokens": 3, "service_tier": "standard"},
            "total_cost_usd": 0.5, "num_turns": 2, "source_ts": "2026-01-01T00:00:00Z",
        })]
    );
}
#[test]
fn lines_without_a_value_or_with_other_types_project_nothing() {
    let mut d = decoder();
    let blank = d.decode(b"  ").unwrap();
    assert!(d.project(&blank, &StreamAccumulator::default()).is_empty());
    let junk = d.decode(b"junk").unwrap();
    assert!(d.project(&junk, &StreamAccumulator::default()).is_empty());
    let rate = json!({"type": "rate_limit_event", "session_id": "s1"});
    for line in [json!({"type": "mystery"}), init("2.1.310"), rate] {
        assert!(project(&mut d, &line).is_empty(), "{line}");
    }
}
