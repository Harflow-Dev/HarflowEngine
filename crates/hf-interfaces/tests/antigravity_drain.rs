#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::task_launch::LiveInputCodecPort;
use hf_domain::{stream_observation::ResultClass, task_launch::LaunchRefusal};
use hf_interfaces::{
    antigravity_input::AntigravityLineCodec, antigravity_ndjson::AntigravityDrain,
};
use serde_json::{Value, json};

fn feed(drain: &mut AntigravityDrain, value: &Value) -> Option<Vec<Value>> {
    let bytes = format!("{value}\n");
    let (used, line) = drain.feed(bytes.as_bytes());
    assert_eq!(used, bytes.len());
    line.map(|line| line.events)
}

fn step(drain: &mut AntigravityDrain, id: &str, body: Value) -> Vec<Value> {
    let mut step = body.as_object().unwrap().clone();
    step.insert("step_index".into(), json!(id));
    step.insert("conversation_id".into(), json!("s"));
    feed(drain, &json!({"event":"step_update","step_update":step})).unwrap()
}

fn write(drain: &mut AntigravityDrain, id: &str) -> Vec<Value> {
    step(
        drain,
        id,
        json!({"step_type":"tool","tool_name":"write_to_file","state":"DONE","tool_info":{}}),
    )
}

fn answer(drain: &mut AntigravityDrain, id: &str, state: &str, text: &str) -> Vec<Value> {
    step(
        drain,
        id,
        json!({"step_type":"agent_response","state":state,"text_delta":text}),
    )
}

fn result(drain: &mut AntigravityDrain, body: Value) -> Vec<Value> {
    feed(drain, &json!({"event":"result","result":body})).unwrap()
}

fn events_of<'a>(events: &'a [Value], kind: &'a str) -> impl Iterator<Item = &'a Value> {
    events.iter().filter(move |event| event["kind"] == kind)
}

#[test]
fn codec_escapes_one_line_and_refuses_blank_text() {
    assert_eq!(
        AntigravityLineCodec
            .encode_user_line("é \" \\ \r\n\t\0")
            .unwrap(),
        [
            r#"{"event": "user", "message": {"content": "é \" \\ \r\n\t\u0000"}}"#.as_bytes(),
            b"\n"
        ]
        .concat()
    );
    for blank in ["", " \t\n", "\u{2003}"] {
        assert_eq!(
            AntigravityLineCodec.encode_user_line(blank),
            Err(LaunchRefusal::InvalidPrompt)
        );
    }
}

#[test]
fn session_bounds_are_measured_in_bytes_for_init_and_step() {
    for (id, valid) in [
        ("é".repeat(2048), true),
        ("é".repeat(2049), false),
        ("a\u{7f}b".into(), false),
    ] {
        for frame in [
            json!({"event":"init","conversation_id":id}),
            json!({"event":"step_update","step_update":{"conversation_id":id}}),
        ] {
            let mut drain = AntigravityDrain::default();
            assert_eq!(feed(&mut drain, &frame).is_some(), valid);
            assert_eq!(drain.fault().is_none(), valid);
            assert_eq!(
                drain.facts().session_id.as_deref(),
                valid.then_some(id.as_str())
            );
        }
    }
}

#[test]
fn denial_at_position_65_still_rejects_pending_writes_and_notice_counts_are_bounded() {
    let mut drain = AntigravityDrain::default();
    assert_eq!(
        events_of(&write(&mut drain, "first"), "tool_call").count(),
        1
    );
    let mut denied = vec![json!({"action":"other"}); 110];
    denied[64] = json!({"action":"write_file"});
    let events = result(
        &mut drain,
        json!({"status":"SUCCESS","denied_actions":denied}),
    );
    assert_eq!(
        events_of(&events, "tool_result").next().unwrap()["ok"],
        false
    );
    assert_eq!(events_of(&events, "notice").count(), 100);
    assert_eq!(drain.facts().notices.len(), 100);
    assert_eq!(drain.facts().denials.len(), 64);
    assert!(
        drain
            .facts()
            .denials
            .iter()
            .all(|entry| !entry.body.0.contains("write_file"))
    );
    let events = result(&mut drain, json!({"status":"ERROR","error":"later"}));
    assert_eq!(events_of(&events, "notice").count(), 1);
    assert_eq!(drain.facts().notices.len(), 100);
}

#[test]
fn long_notice_and_both_denial_body_shapes_are_bounded() {
    let mut drain = AntigravityDrain::default();
    let events = result(
        &mut drain,
        json!({
            "status":"ERROR","error":"é".repeat(5000),
            "denied_actions":[{"action":"é".repeat(600), "display_name":"x".repeat(1100), "detail":"x".repeat(8192)}, "x".repeat(8192)]
        }),
    );
    assert_eq!(
        events_of(&events, "notice").next().unwrap()["text"],
        "é".repeat(4096)
    );
    assert_eq!(drain.facts().notices[0].chars().count(), 4096);
    let denials: Vec<Value> = drain
        .facts()
        .denials
        .iter()
        .map(|entry| serde_json::from_str(&entry.body.0).unwrap())
        .collect();
    let body = &denials[0];
    assert_eq!(body["truncated"], true);
    for key in ["action", "display_name"] {
        assert!(body[key].as_str().unwrap().len() <= 1024);
    }
    assert_eq!(body["classification_basis"]["reason"], "backend_unmeasured");
    assert_eq!(body["denial_category"], "unclassified");
    assert!(body.get("detail").is_none());
    assert_eq!(denials[1], json!({"truncated":true}));
}

#[test]
fn called_ids_and_pending_write_ids_have_independent_byte_budgets() {
    let mut drain = AntigravityDrain::default();
    let id = "a".repeat((1 << 20) - 2);
    assert_eq!(events_of(&write(&mut drain, &id), "tool_call").count(), 1);
    let events = result(&mut drain, json!({"status":"SUCCESS"}));
    assert_eq!(events_of(&events, "tool_result").count(), 1);
    assert!(write(&mut drain, &id).is_empty());
    for _ in 0..2 {
        assert_eq!(
            events_of(&write(&mut drain, "overflow"), "tool_call").count(),
            1
        );
    }
    let events = result(&mut drain, json!({"status":"SUCCESS"}));
    let settled: Vec<_> = events_of(&events, "tool_result").collect();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0]["call_id"], format!("s:{id}"));
    write(&mut drain, "overflow");
    let events = result(&mut drain, json!({"status":"SUCCESS"}));
    assert_eq!(
        events_of(&events, "tool_result").next().unwrap()["call_id"],
        "s:overflow"
    );
}

#[test]
fn pending_write_entry_budget_is_released_after_a_result() {
    let mut drain = AntigravityDrain::default();
    for index in 0..1025 {
        write(&mut drain, &index.to_string());
    }
    let events = result(&mut drain, json!({"status":"SUCCESS"}));
    let confirmed: Vec<_> = events_of(&events, "tool_result").collect();
    assert_eq!(confirmed.len(), 1024);
    assert!(confirmed.iter().all(|event| event["call_id"] != "s:1024"));
    write(&mut drain, "1024");
    let events = result(&mut drain, json!({"status":"SUCCESS"}));
    assert_eq!(
        events_of(&events, "tool_result").next().unwrap()["call_id"],
        "s:1024"
    );
}

#[test]
fn overflow_counts_answer_keys_keeps_deltas_and_resets_at_result() {
    let mut drain = AntigravityDrain::default();
    let chunk = "x".repeat(1 << 20);
    // Finishing this step releases its text and key budget.
    for _ in 0..7 {
        answer(&mut drain, "done", "ACTIVE", &chunk);
    }
    assert_eq!(
        events_of(&answer(&mut drain, "done", "DONE", ""), "assistant_text").count(),
        1
    );
    for _ in 0..7 {
        answer(&mut drain, "pending", "ACTIVE", &chunk);
    }
    let overflow = answer(&mut drain, "pending", "DONE", &chunk);
    assert_eq!(events_of(&overflow, "assistant_delta").count(), 1);
    assert_eq!(events_of(&overflow, "assistant_text").count(), 0);
    let suppressed = answer(&mut drain, "later", "DONE", "still suppressed");
    assert_eq!(events_of(&suppressed, "assistant_delta").count(), 1);
    assert_eq!(events_of(&suppressed, "assistant_text").count(), 0);
    let fallback = result(
        &mut drain,
        json!({"status":"SUCCESS","response":"fallback"}),
    );
    assert_eq!(
        events_of(&fallback, "assistant_text").next().unwrap()["text"],
        "fallback"
    );
    let recovered = answer(&mut drain, "next", "DONE", "recovered");
    assert_eq!(
        events_of(&recovered, "assistant_text").next().unwrap()["text"],
        "recovered"
    );
}

#[test]
fn unfinished_or_blank_steps_do_not_hide_the_response() {
    for (state, text) in [("ACTIVE", "partial"), ("DONE", " \n")] {
        let mut drain = AntigravityDrain::default();
        assert_eq!(
            events_of(&answer(&mut drain, "step", state, text), "assistant_text").count(),
            0
        );
        let events = result(
            &mut drain,
            json!({"status":"SUCCESS","response":"response"}),
        );
        assert_eq!(
            events_of(&events, "assistant_text").next().unwrap()["text"],
            "response"
        );
    }
}

#[test]
fn success_updates_both_terminals_without_erasing_failure_or_valid_totals() {
    let mut drain = AntigravityDrain::default();
    write(&mut drain, "failed");
    let failed = result(
        &mut drain,
        json!({
            "status":"ERROR","num_turns":3,"usage":{"input_tokens":7,"other":true},
            "denied_actions":[{"action":"write_file"}]
        }),
    );
    assert_eq!(
        events_of(&failed, "tool_result").next().unwrap()["ok"],
        false
    );
    for terminal in [&drain.facts().terminal, &drain.facts().latest_result] {
        let terminal = terminal.as_ref().unwrap();
        assert_eq!(terminal.subtype, "ERROR");
        assert_eq!(terminal.class, ResultClass::Error);
        assert!(terminal.is_error);
    }
    for mut body in [json!({}), json!({"num_turns":-1,"usage":[]})] {
        body["status"] = json!("SUCCESS");
        let events = result(&mut drain, body);
        assert_eq!(events_of(&events, "tool_result").count(), 0);
        assert_eq!(drain.facts().num_turns, Some(3));
        let usage = drain.facts().usage.as_ref().unwrap();
        assert_eq!(usage.tokens["input_tokens"], 7);
        assert_eq!(usage.other["other"].0, "true");
        assert_eq!(drain.facts().is_error, Some(true));
        assert!(drain.facts().error_result_seen);
        for terminal in [&drain.facts().terminal, &drain.facts().latest_result] {
            let terminal = terminal.as_ref().unwrap();
            assert_eq!(terminal.subtype, "SUCCESS");
            assert_eq!(terminal.class, ResultClass::Success);
            assert!(!terminal.is_error);
        }
    }
    result(
        &mut drain,
        json!({"status":"SUCCESS","num_turns":4,"usage":{}}),
    );
    assert_eq!(drain.facts().num_turns, Some(4));
    let usage = drain.facts().usage.as_ref().unwrap();
    assert!(usage.tokens.is_empty() && usage.other.is_empty());
}
