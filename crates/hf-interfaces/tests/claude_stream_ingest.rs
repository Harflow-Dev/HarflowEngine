#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Tolerant ingest rows of `ClaudeStreamDecoder::decode`: line admission, records, boundaries.
mod claude_stream_support;
use claude_stream_support::*;
use hf_application::backend_stream::{LineFault, StreamDecoder};
use hf_domain::{backend::RecordKind, stream_observation::StreamRecord};
use hf_interfaces::claude_ndjson::{Boundary, Limits};
use serde_json::json;

fn stream_of(bytes: &[u8]) -> Vec<StreamRecord> {
    decoder().decode(bytes).unwrap().stream
}

#[test]
fn non_json_and_non_object_lines_are_unparsable() {
    let rows: [&[u8]; 11] = [
        b"not json",
        b"{",
        b"[1, 2]",
        b"[]",
        b"42",
        b"\"text\"",
        b"null",
        b"true",
        b"{\"type\": \"result\"} trailing",
        b"{\"a\": 1}{\"b\": 2}",
        b"\xff\xfe",
    ];
    for row in rows {
        let decoded = decoder().decode(row).unwrap();
        assert_eq!(decoded.stream, vec![StreamRecord::Unparsable], "{row:?}");
        assert!(decoded.records.is_empty(), "{row:?}");
        assert_eq!(decoded.boundary, Boundary::None, "{row:?}");
    }
}
#[test]
fn blank_and_whitespace_only_lines_produce_nothing() {
    let rows: [&str; 9] = [
        "",
        " ",
        "\t\t",
        "\r",
        "  \r\n",
        "\u{1c}\u{1d}\u{1e}\u{1f}",
        "\u{a0}\u{2003}\u{3000}",
        "\u{85}\u{2028}\u{2029}",
        "\u{b}\u{c}",
    ];
    for row in rows {
        let decoded = decoder().decode(row.as_bytes()).unwrap();
        assert!(decoded.stream.is_empty(), "{row:?}");
        assert!(decoded.records.is_empty(), "{row:?}");
        assert_eq!(decoded.boundary, Boundary::None, "{row:?}");
    }
}
#[test]
fn surrounding_python_whitespace_is_trimmed_before_parsing() {
    let line = "\u{1c}\u{a0} {\"type\": \"mystery\"} \u{3000}\r\n";
    let decoded = decoder().decode(line.as_bytes()).unwrap();
    assert!(decoded.stream.is_empty());
    assert_eq!(decoded.records.len(), 1);
    assert_eq!(decoded.records[0].kind, RecordKind::Metadata);
}
#[test]
fn zero_width_space_is_not_whitespace_so_the_line_is_unparsable() {
    assert_eq!(
        stream_of("\u{200b}".as_bytes()),
        vec![StreamRecord::Unparsable]
    );
}
#[test]
fn invalid_utf8_decodes_lossily() {
    let mut line =
        br#"{"type":"assistant","session_id":"s1","message":{"content":[{"type":"text","text":"a"#
            .to_vec();
    line.extend_from_slice(b"\xff");
    line.extend_from_slice(br#"b"}]}}"#);
    let mut d = decoder();
    let decoded = d.decode(&line).unwrap();
    assert_eq!(
        decoded.records[0].kind,
        RecordKind::Text("a\u{fffd}b".to_owned())
    );
    let events = d.project(&decoded, &Default::default());
    assert_eq!(events[0]["text"], "a\u{fffd}b");
}
#[test]
fn line_over_eight_mebibytes_is_only_unparsable() {
    let limit = Limits::stream().max_line_bytes;
    assert_eq!(limit, 8 << 20);
    let valid = format!(
        r#"{{"type":"assistant","session_id":"s1","message":{{"content":[{{"type":"text","text":"{}"}}]}}}}"#,
        "x".repeat(limit)
    );
    assert!(valid.len() > limit);
    let decoded = decoder().decode(valid.as_bytes()).unwrap();
    assert_eq!(decoded.stream, vec![StreamRecord::Unparsable]);
    assert!(decoded.records.is_empty());
    assert_eq!(decoded.boundary, Boundary::None);
    // Whitespace past the bound is still a line fault, not a blank line.
    assert_eq!(
        stream_of(&vec![b' '; limit + 1]),
        vec![StreamRecord::Unparsable]
    );
}
#[test]
fn line_of_exactly_the_bound_is_still_read() {
    let limit = Limits::stream().max_line_bytes;
    assert!(
        decoder()
            .decode(&vec![b' '; limit])
            .unwrap()
            .stream
            .is_empty()
    );
    let mut line = br#"{"type":"mystery"}"#.to_vec();
    line.resize(limit, b' ');
    let decoded = decoder().decode(&line).unwrap();
    assert!(decoded.stream.is_empty());
    assert_eq!(decoded.records.len(), 1);
}
#[test]
fn stream_limits_are_the_documented_values() {
    let l = Limits::stream();
    assert_eq!(l.max_line_bytes, 8 << 20);
    assert_eq!(l.max_event_bytes, 8 << 20);
    assert_eq!(l.max_records, 1 << 16);
    assert_eq!(l.max_depth, 128);
    assert_eq!(l.max_identifier_bytes, 4096);
    assert_eq!(l.max_key_bytes, 4096);
    assert_eq!(l.max_collection_members, 1 << 16);
}
#[test]
fn unknown_types_are_ignored_not_refused() {
    let rows = [
        json!({"type": "mystery"}),
        json!({"type": 5}),
        json!({"no_type": true}),
        json!({"type": "system", "subtype": "something_new", "session_id": "s1"}),
        json!({"type": "system", "session_id": "s1"}),
        json!({"type": "system", "subtype": "status", "session_id": "s1", "tools": [{"type": "tool_use"}]}),
        json!({"type": "rate_limit_event", "session_id": "s1", "rate_limit_info": {"status": "allowed"}}),
    ];
    for row in rows {
        let decoded = decode(&mut decoder(), &row).unwrap();
        let session = row["session_id"].as_str();
        let expected: Vec<StreamRecord> = session
            .map(|s| StreamRecord::Session(s.to_owned()))
            .into_iter()
            .collect();
        assert_eq!(decoded.stream, expected, "{row}");
        assert_eq!(decoded.records.len(), 1, "{row}");
        assert_eq!(decoded.records[0].kind, RecordKind::Metadata, "{row}");
        assert_eq!(decoded.boundary, Boundary::None, "{row}");
    }
}
#[test]
fn metadata_record_without_a_session_gets_an_empty_session() {
    let decoded = decode(&mut decoder(), &json!({"type": "mystery"})).unwrap();
    assert_eq!(decoded.records[0].cli_session, "");
    assert_eq!(decoded.records[0].attempt.as_str(), ATTEMPT);
    assert_eq!(decoded.records[0].parent, None);
}
#[test]
fn thinking_and_unknown_blocks_are_ignored() {
    let blocks = json!([
        {"type": "thinking", "thinking": "hmm"},
        {"type": "redacted_thinking"},
        {"type": "server_tool_use", "id": "x"},
        "bare string",
        42,
        {"type": "text", "text": "kept"},
        {"type": "text"},
        {"type": "text", "text": 7},
    ]);
    let decoded = decode(&mut decoder(), &assistant(blocks)).unwrap();
    let kinds: Vec<_> = decoded.records.iter().map(|r| r.kind.clone()).collect();
    assert_eq!(kinds, vec![RecordKind::Text("kept".into())]);
    let only_thinking = assistant(json!([{"type": "thinking", "thinking": "x"}]));
    let decoded = decode(&mut decoder(), &only_thinking).unwrap();
    assert_eq!(decoded.records.len(), 1);
    assert_eq!(decoded.records[0].kind, RecordKind::Metadata);
    assert_eq!(
        decoded.stream,
        vec![
            StreamRecord::Session("s1".into()),
            StreamRecord::TurnActivity
        ]
    );
}
#[test]
fn content_that_is_not_an_array_yields_metadata() {
    for content in [
        json!("plain"),
        json!(null),
        json!({"type": "text"}),
        json!(5),
    ] {
        let decoded = decode(&mut decoder(), &assistant(content)).unwrap();
        assert_eq!(decoded.records.len(), 1);
        assert_eq!(decoded.records[0].kind, RecordKind::Metadata);
    }
}
#[test]
fn records_follow_content_blocks_and_carry_session_and_parent() {
    let line = json!({
        "type": "assistant", "session_id": "sess", "parent_tool_use_id": "toolu_p",
        "message": {"content": [
            {"type": "text", "text": "hi"},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {}},
        ]}
    });
    let decoded = decode(&mut decoder(), &line).unwrap();
    assert_eq!(decoded.records.len(), 2);
    for r in &decoded.records {
        assert_eq!(r.cli_session, "sess");
        assert_eq!(r.parent.as_deref(), Some("toolu_p"));
        assert_eq!(r.attempt.as_str(), ATTEMPT);
    }
    assert_eq!(decoded.records[0].kind, RecordKind::Text("hi".into()));
    assert_eq!(decoded.records[1].kind, RecordKind::ToolUse("t1".into()));
    let results = user(json!([
        {"type": "tool_result", "tool_use_id": "t1", "is_error": 1},
        {"type": "tool_result", "tool_use_id": "t2"},
        {"type": "tool_result", "tool_use_id": "t3", "is_error": ""},
    ]));
    let kinds: Vec<_> = decode(&mut decoder(), &results)
        .unwrap()
        .records
        .into_iter()
        .map(|r| r.kind)
        .collect();
    let result = |id: &str, is_error| RecordKind::ToolResult {
        id: id.into(),
        is_error,
    };
    assert_eq!(
        kinds,
        vec![result("t1", true), result("t2", false), result("t3", false)]
    );
}
#[test]
fn result_records_report_failure_unless_clean_success() {
    let failed = |extra| match &decode(&mut decoder(), &result(extra)).unwrap().records[0].kind {
        RecordKind::Terminal { failed } => *failed,
        other => panic!("{other:?}"),
    };
    assert!(!failed(json!({})));
    assert!(failed(json!({"is_error": true})));
    assert!(failed(json!({"is_error": 1})));
    assert!(failed(json!({"subtype": "error_max_turns"})));
    assert!(failed(json!({"subtype": null})));
    assert!(!failed(json!({"is_error": null})));
    let mut no_subtype = result(json!({}));
    no_subtype.as_object_mut().unwrap().remove("subtype");
    assert!(matches!(
        decode(&mut decoder(), &no_subtype).unwrap().records[0].kind,
        RecordKind::Terminal { failed: true }
    ));
}
#[test]
fn init_record_kind_is_init() {
    let decoded = decode(&mut decoder(), &init("2.1.310")).unwrap();
    assert_eq!(decoded.records[0].kind, RecordKind::Init);
}
#[test]
fn malformed_lines_fail_the_decode() {
    let long_id = "x".repeat(4097);
    let rows = [
        (
            "missing tool_use id",
            assistant(json!([{"type": "tool_use", "name": "Bash"}])),
        ),
        (
            "empty tool_use id",
            assistant(json!([{"type": "tool_use", "id": ""}])),
        ),
        (
            "numeric tool_use id",
            assistant(json!([{"type": "tool_use", "id": 5}])),
        ),
        (
            "control char id",
            assistant(json!([{"type": "tool_use", "id": "a\nb"}])),
        ),
        (
            "oversized id",
            assistant(json!([{"type": "tool_use", "id": long_id}])),
        ),
        (
            "missing result id",
            user(json!([{"type": "tool_result", "content": "x"}])),
        ),
        (
            "assistant text without session",
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "x"}]}}),
        ),
    ];
    for (name, row) in rows {
        assert_eq!(fault(&row), LineFault::Malformed, "{name}");
    }
}
#[test]
fn tool_use_id_at_the_identifier_bound_is_accepted() {
    let id = "x".repeat(4096);
    let decoded = decode(
        &mut decoder(),
        &assistant(json!([{"type": "tool_use", "id": id}])),
    )
    .unwrap();
    assert_eq!(decoded.records[0].kind, RecordKind::ToolUse(id));
}
#[test]
fn stderr_line_uses_the_usage_limit_matcher() {
    let d = decoder();
    assert!(d.stderr_line("Error: usage_limit_reached").is_some());
    assert!(
        d.stderr_line("just chatting about usage_limit_reached")
            .is_none()
    );
}
#[test]
fn unrendered_event_counter_saturates() {
    let mut d = decoder();
    assert_eq!(d.unrendered_events(), 0);
    d.note_unrendered(3);
    d.note_unrendered(u64::MAX);
    assert_eq!(d.unrendered_events(), u64::MAX);
}
#[test]
fn python_only_json_leniency_is_unparsable() {
    // CPython's json accepts these; the stream reader treats them as unparsable lines.
    let rows: [&[u8]; 6] = [
        br#"{"type":"result","total_cost_usd":NaN}"#,
        br#"{"type":"result","total_cost_usd":Infinity}"#,
        br#"{"type":"result","total_cost_usd":-Infinity}"#,
        br#"{"type":"result","total_cost_usd":1e999}"#,
        br#"{"type":"assistant","message":{"content":"\ud800"}}"#,
        br#"{"type":"result",}"#,
    ];
    for row in rows {
        assert_eq!(
            stream_of(row),
            vec![StreamRecord::Unparsable],
            "{}",
            String::from_utf8_lossy(row)
        );
    }
}
#[test]
fn duplicate_keys_keep_the_last_value() {
    let line = br#"{"type":"mystery","type":"result","session_id":"a","session_id":"b","subtype":"success"}"#;
    let decoded = decoder().decode(line).unwrap();
    assert_eq!(decoded.stream[0], StreamRecord::Session("b".into()));
    assert!(matches!(
        decoded.stream.last(),
        Some(StreamRecord::Result(_))
    ));
}
