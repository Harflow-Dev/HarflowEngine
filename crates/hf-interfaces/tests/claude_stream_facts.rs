#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Neutral stream facts read from `result` lines by `ClaudeStreamDecoder`.
mod claude_stream_support;
use claude_stream_support::*;
use hf_domain::stream_observation::{JsonText, ResultClass, ResultFacts, StreamRecord, UsageDelta};
use serde_json::{Value, json};

fn result_facts(line: &Value) -> ResultFacts {
    facts(line)
        .into_iter()
        .find_map(|r| match r {
            StreamRecord::Result(f) => Some(f),
            _ => None,
        })
        .expect("a Result fact")
}
fn without(mut line: Value, key: &str) -> Value {
    line.as_object_mut().unwrap().remove(key);
    line
}
fn text(v: &str) -> JsonText {
    JsonText(v.to_owned())
}

#[test]
fn result_class_table() {
    let rows = [
        (json!({}), ResultClass::Success, false, "success"),
        (
            json!({"is_error": true}),
            ResultClass::Error,
            true,
            "success",
        ),
        (
            json!({"subtype": "error_max_turns"}),
            ResultClass::TurnCap,
            false,
            "error_max_turns",
        ),
        (
            json!({"subtype": "error_max_turns", "is_error": true}),
            ResultClass::TurnCap,
            true,
            "error_max_turns",
        ),
        (
            json!({"subtype": "error_during_execution"}),
            ResultClass::Error,
            false,
            "error_during_execution",
        ),
        (
            json!({"subtype": "Success"}),
            ResultClass::Error,
            false,
            "Success",
        ),
        (json!({"subtype": ""}), ResultClass::Error, false, ""),
    ];
    for (extra, class, is_error, subtype) in rows {
        let f = result_facts(&result(extra.clone()));
        assert_eq!(f.terminal.class, class, "{extra}");
        assert_eq!(f.terminal.is_error, is_error, "{extra}");
        assert_eq!(f.terminal.subtype, subtype, "{extra}");
    }
}
#[test]
fn is_error_uses_python_truthiness() {
    let rows = [
        (json!(true), true),
        (json!(1), true),
        (json!(-1), true),
        (json!(0.5), true),
        (json!("no"), true),
        (json!([0]), true),
        (json!({"a": 1}), true),
        (json!(false), false),
        (json!(0), false),
        (json!(0.0), false),
        (json!(""), false),
        (json!([]), false),
        (json!({}), false),
        (json!(null), false),
    ];
    for (value, expected) in rows {
        let f = result_facts(&result(json!({"is_error": value.clone()})));
        assert_eq!(f.terminal.is_error, expected, "{value}");
    }
}
#[test]
fn missing_is_error_is_false() {
    let f = result_facts(&without(result(json!({})), "is_error"));
    assert!(!f.terminal.is_error);
    assert_eq!(f.terminal.class, ResultClass::Success);
}
#[test]
fn success_with_truthy_non_bool_error_is_error() {
    let f = result_facts(&result(json!({"is_error": "yes"})));
    assert_eq!(f.terminal.class, ResultClass::Error);
}
#[test]
fn subtype_missing_null_and_non_string_render_like_python_str() {
    let rows = [
        (None, "unknown", ResultClass::Error),
        (Some(json!(null)), "None", ResultClass::Error),
        (Some(json!(5)), "5", ResultClass::Error),
        (Some(json!(true)), "True", ResultClass::Error),
        (Some(json!(1.5)), "1.5", ResultClass::Error),
    ];
    for (subtype, rendered, class) in rows {
        let line = match &subtype {
            None => without(result(json!({})), "subtype"),
            Some(v) => result(json!({"subtype": v})),
        };
        let f = result_facts(&line);
        assert_eq!(f.terminal.subtype, rendered, "{subtype:?}");
        assert_eq!(f.terminal.class, class, "{subtype:?}");
    }
}
#[test]
fn subtype_is_truncated_to_one_hundred_characters() {
    let exact = "a".repeat(100);
    assert_eq!(
        result_facts(&result(json!({"subtype": exact})))
            .terminal
            .subtype,
        exact
    );
    let long = "b".repeat(101);
    assert_eq!(
        result_facts(&result(json!({"subtype": long})))
            .terminal
            .subtype,
        "b".repeat(100)
    );
    // Characters, not bytes: a two-byte character counts once.
    let wide = "é".repeat(150);
    assert_eq!(
        result_facts(&result(json!({"subtype": wide})))
            .terminal
            .subtype,
        "é".repeat(100)
    );
}
#[test]
fn summary_is_the_result_string_only() {
    assert_eq!(
        result_facts(&result(json!({"result": "done"})))
            .summary
            .as_deref(),
        Some("done")
    );
    assert_eq!(
        result_facts(&result(json!({"result": ""})))
            .summary
            .as_deref(),
        Some("")
    );
    for other in [json!(null), json!(5), json!(["a"]), json!({"a": 1})] {
        assert_eq!(
            result_facts(&result(json!({"result": other}))).summary,
            None
        );
    }
    assert_eq!(result_facts(&result(json!({}))).summary, None);
}
#[test]
fn num_turns_accepts_only_non_negative_integers() {
    let rows = [
        (json!(3), Some(3)),
        (json!(0), Some(0)),
        (json!(u64::MAX), Some(u64::MAX)),
        (json!(-1), None),
        (json!(2.5), None),
        (json!(3.0), None),
        (json!("3"), None),
        (json!(true), None),
        (json!(null), None),
    ];
    for (value, expected) in rows {
        let f = result_facts(&result(json!({"num_turns": value.clone()})));
        assert_eq!(f.num_turns, expected, "{value}");
    }
    assert_eq!(result_facts(&result(json!({}))).num_turns, None);
}
#[test]
fn cost_accepts_json_numbers_only() {
    let rows = [
        (json!(0.25), Some(0.25)),
        (json!(3), Some(3.0)),
        (json!(0), Some(0.0)),
        (json!(-1.5), Some(-1.5)),
        (json!("0.25"), None),
        (json!(true), None),
        (json!(null), None),
        (json!([1]), None),
    ];
    for (value, expected) in rows {
        let f = result_facts(&result(json!({"total_cost_usd": value.clone()})));
        assert_eq!(f.cost, expected, "{value}");
    }
}
#[test]
fn usage_token_counts_and_other_values_are_split() {
    let f = result_facts(&result(json!({"usage": {
        "input_tokens": 10,
        "output_tokens": 0,
        "cache_creation_input_tokens": 5,
        "cache_read_input_tokens": 7,
        "service_tier": "standard",
        "server_tool_use": {"web_search_requests": 2, "a": null},
    }})));
    let usage = f.usage.unwrap();
    let mut tokens = usage.tokens.clone();
    tokens.sort();
    assert_eq!(
        tokens,
        vec![
            ("cache_creation_input_tokens", 5),
            ("cache_read_input_tokens", 7),
            ("input_tokens", 10),
            ("output_tokens", 0),
        ]
    );
    let mut other = usage.other.clone();
    other.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        other,
        vec![
            (
                "server_tool_use".to_owned(),
                text(r#"{"a":null,"web_search_requests":2}"#)
            ),
            ("service_tier".to_owned(), text("\"standard\"")),
        ]
    );
}
#[test]
fn usage_non_count_token_value_moves_to_other() {
    let rows = [
        (json!(1.5), "1.5"),
        (json!("12"), "\"12\""),
        (json!(true), "true"),
        (json!(null), "null"),
        (json!([1, 2]), "[1,2]"),
    ];
    for (value, rendered) in rows {
        let f = result_facts(&result(json!({"usage": {"input_tokens": value.clone()}})));
        let usage = f.usage.unwrap();
        assert!(usage.tokens.is_empty(), "{value}");
        assert_eq!(
            usage.other,
            vec![("input_tokens".to_owned(), text(rendered))],
            "{value}"
        );
    }
}
#[test]
fn usage_negative_integer_token_is_ignored_entirely() {
    let f = result_facts(&result(
        json!({"usage": {"input_tokens": -4, "output_tokens": 2}}),
    ));
    let usage = f.usage.unwrap();
    assert_eq!(usage.tokens, vec![("output_tokens", 2)]);
    assert!(usage.other.is_empty());
}
#[test]
fn usage_shapes() {
    let empty = result_facts(&result(json!({"usage": {}}))).usage;
    assert_eq!(empty, Some(UsageDelta::default()));
    for not_object in [json!(null), json!([1]), json!("x"), json!(5)] {
        assert_eq!(
            result_facts(&result(json!({"usage": not_object}))).usage,
            None
        );
    }
    assert_eq!(result_facts(&result(json!({}))).usage, None);
}
#[test]
fn result_denial_ids_keep_only_non_empty_string_ids() {
    let f = result_facts(&result(json!({"permission_denials": [
        {"tool_use_id": "a"}, {"tool_use_id": ""}, {"tool_use_id": 5}, {"x": 1}, "str", {"tool_use_id": "b"}, null,
    ]})));
    assert_eq!(f.denial_ids, vec!["a".to_owned(), "b".to_owned()]);
    for bad in [json!(null), json!("x"), json!({"tool_use_id": "a"})] {
        assert!(
            result_facts(&result(json!({"permission_denials": bad})))
                .denial_ids
                .is_empty()
        );
    }
}
#[test]
fn result_line_orders_denials_before_result() {
    let records = facts(&result(json!({"permission_denials": []})));
    assert_eq!(records.len(), 3);
    assert!(matches!(records[0], StreamRecord::Session(_)));
    assert_eq!(records[1], StreamRecord::Denials(vec![]));
    assert!(matches!(records[2], StreamRecord::Result(_)));
    let records = facts(&result(json!({})));
    assert!(
        !records
            .iter()
            .any(|r| matches!(r, StreamRecord::Denials(_)))
    );
}
