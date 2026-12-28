#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_interfaces::antigravity_ndjson::AntigravityDrain;
use serde_json::{Value, json};

fn feed(drain: &mut AntigravityDrain, value: Value) -> Vec<Value> {
    let bytes = format!("{value}\n");
    let (used, line) = drain.feed(bytes.as_bytes());
    assert_eq!(used, bytes.len());
    line.unwrap().events
}

fn step(drain: &mut AntigravityDrain, mut step: Value) -> Vec<Value> {
    step["conversation_id"] = json!("session");
    feed(drain, json!({"event":"step_update","step_update":step}))
}

fn result(drain: &mut AntigravityDrain, body: Value) -> Vec<Value> {
    feed(drain, json!({"event":"result","result":body}))
}

fn notices(events: &[Value]) -> usize {
    events
        .iter()
        .filter(|event| event["kind"] == "notice")
        .count()
}

#[test]
fn denials_repeat_within_a_result_and_only_new_entries_appear_in_later_results() {
    let mut drain = AntigravityDrain::default();
    let old = json!({"action":"write_file","display_name":"Edit"});
    let new = json!({"action":"write_file","display_name":"Write"});
    for (entries, expected) in [
        (json!([old, old]), 2),
        (json!([old, new]), 1),
        (json!([old, new]), 0),
    ] {
        let events = result(
            &mut drain,
            json!({"status":"SUCCESS","denied_actions":entries}),
        );
        assert_eq!(notices(&events), expected);
        if expected == 1 {
            assert!(events.iter().any(|event| {
                event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("(Write)"))
            }));
        }
    }
    assert_eq!(drain.facts().notices.len(), 3);
    assert_eq!(drain.facts().denials.len(), 3);
}

#[test]
fn an_entry_larger_than_the_history_budget_can_repeat() {
    let mut drain = AntigravityDrain::default();
    let denied = json!({"action":"write_file","detail":"x".repeat(1 << 20)});
    for _ in 0..2 {
        let events = result(
            &mut drain,
            json!({"status":"SUCCESS","denied_actions":[denied]}),
        );
        assert_eq!(notices(&events), 1);
    }
    assert_eq!(drain.facts().denials.len(), 2);
}

fn write(drain: &mut AntigravityDrain, state: &str) -> Vec<Value> {
    step(
        drain,
        json!({
            "step_index":1,"step_type":"tool","tool_name":"write_file","state":state,
            "tool_info":{"parameters":{"Path":"/work/file"}}
        }),
    )
}

#[test]
fn quota_veto_uses_current_failures_and_denials() {
    let old = json!({"action":"write_file","display_name":"Edit"});
    for (denied, state, expected) in [
        (json!([old]), None, true),
        (json!([old]), Some("DONE"), true),
        (json!([old]), Some("ERROR"), false),
        (Value::Null, Some("ERROR"), true),
        (json!({"action":"write_file"}), None, false),
    ] {
        let mut drain = AntigravityDrain::default();
        if !denied.is_null() {
            result(
                &mut drain,
                json!({"status":"SUCCESS","denied_actions":[old]}),
            );
        }
        if let Some(state) = state {
            write(&mut drain, "ACTIVE");
            let events = write(&mut drain, state);
            let tool = events
                .iter()
                .find(|event| event["kind"] == "tool_result")
                .unwrap();
            assert_eq!(tool["ok"], state == "DONE");
        }
        let mut error = json!({"status":"ERROR","error":"insufficient_quota"});
        if !denied.is_null() {
            error["denied_actions"] = denied;
        }
        let events = result(&mut drain, error);
        assert!(events.iter().all(|event| event["kind"] != "tool_result"));
        assert_eq!(
            drain.facts().failure_diagnostic.is_some(),
            expected,
            "{state:?}"
        );
    }
}

fn resumed() -> AntigravityDrain {
    let mut drain = AntigravityDrain::default();
    step(
        &mut drain,
        json!({"step_index":2,"step_type":"user_input","state":"DONE"}),
    );
    drain
}

fn answer(drain: &mut AntigravityDrain, index: Value, usage: Value) {
    let mut step_body = json!({"step_index":index,"step_type":"agent_response","state":"DONE"});
    if !usage.is_null() {
        step_body["usage"] = usage;
    }
    step(drain, step_body);
}

fn totals(drain: &mut AntigravityDrain, status: &str, turns: u64, tokens: u64) {
    let events = result(
        drain,
        json!({
            "status":status,"num_turns":turns,"usage":{"input_tokens":tokens,"output_tokens":10,"other":true}
        }),
    );
    let usage = events
        .iter()
        .find(|event| event["kind"] == "usage")
        .unwrap();
    assert_eq!(usage["num_turns"], json!(drain.facts().num_turns));
    let facts = drain.facts().usage.as_ref().unwrap();
    assert_eq!(usage["usage"]["input_tokens"], facts.tokens["input_tokens"]);
    assert_eq!(usage["usage"]["other"], true);
}

fn assert_totals(drain: &AntigravityDrain, turns: u64, tokens: u64) {
    assert_eq!(drain.facts().num_turns, Some(turns));
    assert_eq!(
        drain.facts().usage.as_ref().unwrap().tokens["input_tokens"],
        tokens
    );
}

#[test]
fn resumed_totals_use_one_offset_even_after_a_failed_first_result() {
    for status in ["SUCCESS", "ERROR"] {
        let mut drain = resumed();
        answer(
            &mut drain,
            json!(3),
            json!({"input_tokens":4,"output_tokens":1}),
        );
        answer(
            &mut drain,
            json!(3),
            json!({"input_tokens":99,"output_tokens":99}),
        );
        answer(&mut drain, json!(4), json!({"input_tokens":2}));
        totals(&mut drain, status, 3, 20);
        assert_totals(&drain, 1, 6);
        assert_eq!(
            drain.facts().usage.as_ref().unwrap().tokens["output_tokens"],
            10
        );
        totals(&mut drain, "SUCCESS", 4, 25);
        assert_totals(&drain, 2, 11);
        totals(&mut drain, "SUCCESS", 1, 10);
        assert_totals(&drain, 0, 0);
    }
}

#[test]
fn insufficient_step_evidence_or_first_result_without_totals_keeps_reported_totals() {
    for steps in [
        vec![],
        vec![(json!(3), Value::Null)],
        vec![
            (json!(3), json!({"input_tokens":4})),
            (json!(4), Value::Null),
        ],
        vec![(json!("3"), json!({"input_tokens":4}))],
    ] {
        let mut drain = resumed();
        for (index, usage) in steps {
            answer(&mut drain, index, usage);
        }
        totals(&mut drain, "SUCCESS", 3, 20);
        assert_totals(&drain, 3, 20);
    }
    let mut drain = resumed();
    answer(&mut drain, json!(3), json!({"input_tokens":4}));
    result(&mut drain, json!({"status":"SUCCESS"}));
    totals(&mut drain, "SUCCESS", 3, 20);
    assert_totals(&drain, 3, 20);
}

#[test]
fn first_total_below_step_sum_and_zero_turns_produce_no_offset() {
    let mut drain = resumed();
    answer(&mut drain, json!(3), json!({"input_tokens":14}));
    totals(&mut drain, "SUCCESS", 0, 10);
    assert_totals(&drain, 0, 10);
    totals(&mut drain, "SUCCESS", 3, 20);
    assert_totals(&drain, 3, 20);
}

#[test]
fn the_history_budget_is_cumulative_and_keeps_what_it_already_holds() {
    let mut drain = AntigravityDrain::default();
    let entry = |name: &str| json!({"action":"write_file","display_name":name,"detail":"x".repeat(600_000)});
    for (entries, expected) in [
        (json!([entry("held")]), 1),
        (json!([entry("extra")]), 1),
        (json!([entry("held"), entry("extra")]), 1),
    ] {
        let events = result(
            &mut drain,
            json!({"status":"SUCCESS","denied_actions":entries}),
        );
        assert_eq!(notices(&events), expected);
    }
}

#[test]
fn a_failed_tool_vetoes_only_the_next_result() {
    let mut drain = AntigravityDrain::default();
    let old = json!([{"action":"write_file"}]);
    result(&mut drain, json!({"status":"SUCCESS","denied_actions":old}));
    write(&mut drain, "ACTIVE");
    write(&mut drain, "ERROR");
    for expected in [false, true] {
        result(
            &mut drain,
            json!({"status":"ERROR","error":"insufficient_quota","denied_actions":old}),
        );
        assert_eq!(drain.facts().failure_diagnostic.is_some(), expected);
    }
}

#[test]
fn a_result_with_omitted_events_still_updates_the_history() {
    let mut drain = AntigravityDrain::default();
    let valid = json!({"action":"write_file"});
    let events = result(
        &mut drain,
        json!({"status":"SUCCESS","denied_actions":[valid, {"action":[]}]}),
    );
    assert!(events.is_empty());
    let events = result(
        &mut drain,
        json!({"status":"SUCCESS","denied_actions":[valid]}),
    );
    assert_eq!(notices(&events), 0);
    assert_eq!(drain.facts().denials.len(), 2);
}

#[test]
fn an_older_write_name_is_denied_by_a_repeated_denial() {
    let mut drain = AntigravityDrain::default();
    let body = json!({"status":"SUCCESS","denied_actions":[{"action":"write_file"}]});
    result(&mut drain, body.clone());
    for state in ["ACTIVE", "DONE"] {
        step(
            &mut drain,
            json!({
                "step_index":1,"step_type":"tool","tool_name":"write_to_file","state":state,
                "tool_info":{"parameters":{}}
            }),
        );
    }
    let events = result(&mut drain, body);
    let tool = events
        .iter()
        .find(|event| event["kind"] == "tool_result")
        .unwrap();
    assert_eq!(tool["ok"], false);
}

#[test]
fn lower_step_indexes_are_skipped_and_step_sums_saturate() {
    let mut drain = resumed();
    answer(&mut drain, json!(5), json!({"input_tokens":4}));
    answer(&mut drain, json!(3), json!({"input_tokens":9}));
    totals(&mut drain, "SUCCESS", 3, 20);
    assert_totals(&drain, 1, 4);

    let mut drain = resumed();
    answer(&mut drain, json!(3), json!({"input_tokens":u64::MAX}));
    answer(&mut drain, json!(4), json!({"input_tokens":5}));
    totals(&mut drain, "SUCCESS", 3, 20);
    assert_totals(&drain, 1, 20);
}
