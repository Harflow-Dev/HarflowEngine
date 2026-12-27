#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Tool result, text, notice and usage monitor event builders.
use hf_domain::stream_observation::{
    JsonText, ResultClass, ResultFacts, StreamAccumulator, StreamRecord, TerminalResult, UsageDelta,
};
use hf_interfaces::stream_events::{
    assistant_delta, assistant_text, notice, tool_result, usage, user_message,
};
use serde_json::{Value, json};

#[test]
fn tool_result_ok_and_string_output() {
    let event = tool_result(&json!("c1"), true, &json!("out"), None, None);
    assert_eq!(
        event,
        json!({"kind": "tool_result", "call_id": "c1", "ok": true, "output_tail": "out"})
    );
    let failed = tool_result(&json!(3), false, &json!(""), None, Some("ts"));
    assert_eq!(
        failed,
        json!({"kind": "tool_result", "call_id": "3", "ok": false, "output_tail": "", "source_ts": "ts"})
    );
}
#[test]
fn tool_result_keeps_the_tail_of_long_output() {
    let long = format!("{}END", "x".repeat(10_000));
    let event = tool_result(&json!("c"), true, &json!(long), None, None);
    let tail = event["output_tail"].as_str().unwrap();
    assert_eq!(tail.len(), 4096);
    assert!(tail.ends_with("END"));
    let exact = "y".repeat(4096);
    assert_eq!(
        tool_result(&json!("c"), true, &json!(exact), None, None)["output_tail"],
        exact
    );
    let straddle = format!("é{}", "z".repeat(4095));
    assert_eq!(
        tool_result(&json!("c"), true, &json!(straddle), None, None)["output_tail"],
        "z".repeat(4095)
    );
}
#[test]
fn tool_result_non_string_output() {
    for falsy in [
        json!(null),
        json!(false),
        json!(0),
        json!(0.0),
        json!([]),
        json!({}),
    ] {
        let event = tool_result(&json!("c"), true, &falsy, None, None);
        assert_eq!(event["output_tail"], "", "{falsy}");
    }
    let rows = [
        (json!(5), "5"),
        (json!(true), "true"),
        (json!({"a": "é", "b": [1]}), r#"{"a": "é", "b": [1]}"#),
        (json!([1, "x"]), "[1, \"x\"]"),
    ];
    for (value, expected) in rows {
        assert_eq!(
            tool_result(&json!("c"), true, &value, None, None)["output_tail"],
            expected,
            "{value}"
        );
    }
    let big = json!({"k": "w".repeat(10_000)});
    let rendered = tool_result(&json!("c"), true, &big, None, None);
    let tail = rendered["output_tail"].as_str().unwrap();
    assert_eq!(tail.len(), 4096);
    assert!(tail.ends_with("\"}"));
}
type TextBuilder = fn(&str, Option<&str>, Option<i64>, Option<&str>) -> Value;

#[test]
fn assistant_text_and_delta_optional_fields() {
    let builders: [(&str, TextBuilder); 2] = [
        ("assistant_text", assistant_text),
        ("assistant_delta", assistant_delta),
    ];
    for (kind, build) in builders {
        assert_eq!(
            build("t", None, None, None),
            json!({"kind": kind, "text": "t"})
        );
        assert_eq!(
            build("t", Some("m"), Some(0), Some("ts")),
            json!({"kind": kind, "text": "t", "message_id": "m", "block_index": 0, "source_ts": "ts"})
        );
        assert_eq!(
            build("", Some(""), None, None),
            json!({"kind": kind, "text": "", "message_id": ""})
        );
        assert_eq!(build("t", None, Some(-1), None)["block_index"], -1);
    }
}
#[test]
fn user_message_and_notice() {
    assert_eq!(
        user_message("hi", "initial", None),
        json!({"kind": "user_message", "text": "hi", "source": "initial"})
    );
    assert_eq!(
        user_message("hi", "send", Some("ts")),
        json!({"kind": "user_message", "text": "hi", "source": "send", "source_ts": "ts"})
    );
    assert_eq!(
        notice("careful", None),
        json!({"kind": "notice", "text": "careful"})
    );
    assert_eq!(
        notice("careful", Some("ts")),
        json!({"kind": "notice", "text": "careful", "source_ts": "ts"})
    );
}
fn result_facts(cost: Option<f64>, turns: Option<u64>, usage: Option<UsageDelta>) -> StreamRecord {
    StreamRecord::Result(ResultFacts {
        terminal: TerminalResult {
            subtype: "success".into(),
            is_error: false,
            class: ResultClass::Success,
        },
        summary: None,
        num_turns: turns,
        cost,
        usage,
        denial_ids: vec![],
    })
}
#[test]
fn usage_event_of_an_empty_accumulator() {
    let event = usage(&StreamAccumulator::default(), None);
    assert_eq!(
        event,
        json!({"kind": "usage", "usage": null, "total_cost_usd": null, "num_turns": null})
    );
}
#[test]
fn usage_event_merges_tokens_and_other_values() {
    let mut acc = StreamAccumulator::default();
    acc.apply(result_facts(
        Some(0.25),
        Some(2),
        Some(UsageDelta {
            tokens: vec![("input_tokens", 3), ("output_tokens", 4)],
            other: vec![
                ("service_tier".into(), JsonText("\"standard\"".into())),
                ("nested".into(), JsonText("{\"a\":[1]}".into())),
                ("broken".into(), JsonText("{not json".into())),
            ],
        }),
    ));
    acc.apply(result_facts(
        Some(1.0),
        Some(1),
        Some(UsageDelta {
            tokens: vec![("input_tokens", 10)],
            other: vec![],
        }),
    ));
    let event = usage(&acc, Some("ts"));
    assert_eq!(
        event,
        json!({
            "kind": "usage",
            "usage": {
                "input_tokens": 13, "output_tokens": 4, "service_tier": "standard",
                "nested": {"a": [1]}, "broken": null,
            },
            "total_cost_usd": 1.0, "num_turns": 3, "source_ts": "ts",
        })
    );
}
#[test]
fn usage_event_without_usage_but_with_cost() {
    let mut acc = StreamAccumulator::default();
    acc.apply(result_facts(Some(0.0), None, None));
    let event = usage(&acc, None);
    assert_eq!(event["usage"], Value::Null);
    assert_eq!(event["total_cost_usd"], json!(0.0));
    assert_eq!(event["num_turns"], Value::Null);
}
