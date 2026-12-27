#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Truncation helpers, `preview` and the `tool_call` event builder.
use hf_interfaces::stream_events::{
    EDIT_TEXT_BYTES, INPUT_PREVIEW_BYTES, OUTPUT_TAIL_BYTES, ToolCall, preview, tool_call,
    truncate_head, truncate_tail,
};
use serde_json::{Value, json};

fn call(input: &Value) -> Value {
    tool_call(&ToolCall {
        call_id: &json!("c1"),
        tool: &json!("Bash"),
        category: "shell",
        input,
        path: None,
        command: None,
        cwd: None,
        workdir: None,
        edit: None,
        source_ts: None,
    })
}
fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

#[test]
fn limits_are_the_documented_sizes() {
    assert_eq!(INPUT_PREVIEW_BYTES, 2048);
    assert_eq!(EDIT_TEXT_BYTES, 8192);
    assert_eq!(OUTPUT_TAIL_BYTES, 4096);
}
#[test]
fn truncate_head_table() {
    let rows = [
        ("", 0, ""),
        ("abc", 0, ""),
        ("abc", 2, "ab"),
        ("abc", 3, "abc"),
        ("abc", 99, "abc"),
        ("aé", 1, "a"),
        ("aé", 2, "a"),
        ("aé", 3, "aé"),
        ("é", 1, ""),
        ("\u{1F600}x", 3, ""),
        ("\u{1F600}x", 4, "\u{1F600}"),
        ("\u{1F600}x", 5, "\u{1F600}x"),
        ("a\u{1F600}", 4, "a"),
        ("日本語", 7, "日本"),
    ];
    for (text, limit, expected) in rows {
        assert_eq!(truncate_head(text, limit), expected, "{text:?} {limit}");
    }
}
#[test]
fn truncate_tail_table() {
    let rows = [
        ("", 0, ""),
        ("abc", 0, ""),
        ("abc", 2, "bc"),
        ("abc", 3, "abc"),
        ("abc", 99, "abc"),
        ("éa", 1, "a"),
        ("éa", 2, "a"),
        ("éa", 3, "éa"),
        ("é", 1, ""),
        ("x\u{1F600}", 3, ""),
        ("x\u{1F600}", 4, "\u{1F600}"),
        ("\u{1F600}a", 2, "a"),
        ("日本語", 7, "本語"),
    ];
    for (text, limit, expected) in rows {
        assert_eq!(truncate_tail(text, limit), expected, "{text:?} {limit}");
    }
}
#[test]
fn truncation_never_exceeds_the_limit_or_breaks_characters() {
    let text = "aé日😀".repeat(50);
    for limit in 0..text.len() + 3 {
        let head = truncate_head(&text, limit);
        let tail = truncate_tail(&text, limit);
        assert!(head.len() <= limit && tail.len() <= limit);
        assert!(text.starts_with(&head) && text.ends_with(&tail));
        // At most one character's worth of bytes is lost to the boundary.
        let kept = limit.min(text.len());
        assert!(head.len() + 4 > kept && tail.len() + 4 > kept, "{limit}");
    }
}
#[test]
fn preview_of_strings_and_values() {
    assert_eq!(preview(&json!("raw text")), "raw text");
    assert_eq!(preview(&json!("")), "");
    assert_eq!(preview(&json!({"b": 1, "a": "é"})), r#"{"a": "é", "b": 1}"#);
    assert_eq!(preview(&json!(null)), "null");
    assert_eq!(preview(&json!(7)), "7");
    assert_eq!(preview(&json!(true)), "true");
    assert_eq!(preview(&json!([1.5, "x"])), "[1.5, \"x\"]");
}
#[test]
fn preview_truncates_to_two_kib_on_a_character_boundary() {
    assert_eq!(preview(&json!("x".repeat(5000))).len(), 2048);
    assert_eq!(preview(&json!("x".repeat(2048))).len(), 2048);
    let straddling = format!("{}é", "x".repeat(2047));
    assert_eq!(preview(&json!(straddling)), "x".repeat(2047));
    let object = json!({"k": "y".repeat(5000)});
    let rendered = preview(&object);
    assert_eq!(rendered.len(), 2048);
    assert!(rendered.starts_with("{\"k\": \"yyy"));
}
#[test]
fn tool_call_minimal_shape() {
    let event = call(&json!({}));
    assert_eq!(
        event,
        json!({"kind": "tool_call", "call_id": "c1", "tool": "Bash", "category": "shell", "input_preview": "{}"})
    );
}
#[test]
fn tool_call_category_falls_back_to_other() {
    for category in [
        "read", "search", "edit", "write", "shell", "mcp", "web", "other",
    ] {
        let event = tool_call(&ToolCall {
            call_id: &json!("c"),
            tool: &json!("t"),
            category,
            input: &json!({}),
            path: None,
            command: None,
            cwd: None,
            workdir: None,
            edit: None,
            source_ts: None,
        });
        assert_eq!(event["category"], category);
    }
    for category in ["", "Shell", "SHELL", "bogus", "shell ", "task"] {
        let event = tool_call(&ToolCall {
            call_id: &json!("c"),
            tool: &json!("t"),
            category,
            input: &json!({}),
            path: None,
            command: None,
            cwd: None,
            workdir: None,
            edit: None,
            source_ts: None,
        });
        assert_eq!(event["category"], "other", "{category:?}");
    }
}
#[test]
fn tool_call_ids_are_coerced_like_python_str() {
    let build = |call_id: Value, tool: Value| {
        tool_call(&ToolCall {
            call_id: &call_id,
            tool: &tool,
            category: "other",
            input: &json!({}),
            path: None,
            command: None,
            cwd: None,
            workdir: None,
            edit: None,
            source_ts: None,
        })
    };
    let e = build(json!(null), json!(null));
    assert_eq!(
        (e["call_id"].as_str(), e["tool"].as_str()),
        (Some(""), Some(""))
    );
    let e = build(json!(5), json!(true));
    assert_eq!(
        (e["call_id"].as_str(), e["tool"].as_str()),
        (Some("5"), Some("True"))
    );
    let e = build(json!(1.5), json!(false));
    assert_eq!(
        (e["call_id"].as_str(), e["tool"].as_str()),
        (Some("1.5"), Some("False"))
    );
    let e = build(json!("id"), json!("é"));
    assert_eq!(
        (e["call_id"].as_str(), e["tool"].as_str()),
        (Some("id"), Some("é"))
    );
}
#[test]
fn tool_call_path_and_command_only_when_non_empty() {
    let build = |path, command| {
        tool_call(&ToolCall {
            call_id: &json!("c"),
            tool: &json!("t"),
            category: "read",
            input: &json!({}),
            path,
            command,
            cwd: None,
            workdir: None,
            edit: None,
            source_ts: None,
        })
    };
    let e = build(Some("/p"), Some("ls"));
    assert_eq!(
        (e["path"].as_str(), e["command"].as_str()),
        (Some("/p"), Some("ls"))
    );
    for (path, command) in [(None, None), (Some(""), Some(""))] {
        let e = build(path, command);
        assert!(e.get("path").is_none() && e.get("command").is_none());
    }
}
#[test]
fn tool_call_cwd_prefers_cwd_then_workdir_by_python_truthiness() {
    let rows = [
        (json!({"cwd": "/a", "workdir": "/b"}), Some("/a")),
        (json!({"workdir": "/b"}), Some("/b")),
        (json!({"cwd": "", "workdir": "/b"}), Some("/b")),
        (json!({"cwd": null, "workdir": "/b"}), Some("/b")),
        (json!({"cwd": 0, "workdir": "/b"}), Some("/b")),
        (json!({"cwd": false, "workdir": "/b"}), Some("/b")),
        (json!({"cwd": [], "workdir": "/b"}), Some("/b")),
        (json!({"cwd": "/a", "workdir": ""}), Some("/a")),
        // A truthy non-string cwd wins and is then not usable.
        (json!({"cwd": 5, "workdir": "/b"}), None),
        (json!({"cwd": ["x"], "workdir": "/b"}), None),
        (json!({"cwd": true, "workdir": "/b"}), None),
        (json!({"cwd": "", "workdir": 7}), None),
        (json!({"cwd": "", "workdir": ""}), None),
        (json!({}), None),
        (json!(null), None),
        (json!("cwd"), None),
        (json!(["cwd", "/a"]), None),
        (json!(5), None),
    ];
    for (input, expected) in rows {
        let event = call(&input);
        assert_eq!(
            event.get("cwd").and_then(Value::as_str),
            expected,
            "{input}"
        );
    }
}
#[test]
fn tool_call_edit_heads_are_capped_independently() {
    let big = "é".repeat(5000);
    let straddle = format!("{}é", "a".repeat(8191));
    let event = tool_call(&ToolCall {
        call_id: &json!("c"),
        tool: &json!("Edit"),
        category: "edit",
        input: &json!({}),
        path: None,
        command: None,
        cwd: None,
        workdir: None,
        edit: Some((&big, &straddle)),
        source_ts: None,
    });
    assert_eq!(event["edit"]["old"].as_str().unwrap().len(), 8192);
    assert_eq!(event["edit"]["new"], "a".repeat(8191));
    let small = tool_call(&ToolCall {
        call_id: &json!("c"),
        tool: &json!("Edit"),
        category: "edit",
        input: &json!({}),
        path: None,
        command: None,
        cwd: None,
        workdir: None,
        edit: Some(("", "n")),
        source_ts: None,
    });
    assert_eq!(small["edit"], json!({"old": "", "new": "n"}));
}
#[test]
fn tool_call_source_ts_and_key_set() {
    let event = tool_call(&ToolCall {
        call_id: &json!("c"),
        tool: &json!("t"),
        category: "shell",
        input: &json!({"cwd": "/w"}),
        path: Some("/p"),
        command: Some("ls"),
        cwd: None,
        workdir: None,
        edit: Some(("a", "b")),
        source_ts: Some("2026-01-01T00:00:00Z"),
    });
    let mut k = keys(&event);
    k.sort();
    assert_eq!(
        k,
        vec![
            "call_id",
            "category",
            "command",
            "cwd",
            "edit",
            "input_preview",
            "kind",
            "path",
            "source_ts",
            "tool"
        ]
    );
    assert_eq!(event["source_ts"], "2026-01-01T00:00:00Z");
}
