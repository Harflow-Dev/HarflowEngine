#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_interfaces::{stream_drain::DrainedLine, vibe_ndjson::VibeDrain};
use serde_json::{Value, json};

fn line(drain: &mut VibeDrain, value: Value) -> Option<DrainedLine> {
    let text = format!("{value}\n");
    let (used, event) = drain.feed(text.as_bytes());
    assert_eq!(used, text.len());
    event
}

fn start(drain: &mut VibeDrain, session: &str, turn: &str) -> Option<DrainedLine> {
    line(
        drain,
        json!({
            "type":"message", "sessionId":session, "turnId":turn,
            "role":"user", "source":"turn_start"
        }),
    )
}

fn active() -> VibeDrain {
    let mut drain = VibeDrain::default();
    start(&mut drain, "s", "t").unwrap();
    drain
}

fn answer(drain: &mut VibeDrain, text: &str) {
    line(
        drain,
        json!({
            "type":"message", "turnId":"t", "role":"assistant", "content":[{"text":text}]
        }),
    )
    .unwrap();
}

fn callback(drain: &mut VibeDrain, id: &str, tool: &str, title: &str, input: &Value) {
    line(drain, json!({
        "type":"callback", "turnId":"t", "relatedEntryId":id, "title":title,
        "detail":{"kind":"approval", "effect":{"toolName":tool, "input":input},
            "requiredPermissions":[{"scope":"command_pattern","invocationPattern":"ls","sessionPattern":"ls *"}]}
    })).unwrap();
}

fn effect(drain: &mut VibeDrain, id: &str, tool: &str, input: &Value) {
    line(
        drain,
        json!({
            "type":"effect","turnId":"t","sessionId":"s","id":id,"title":"run",
            "detail":{"kind":"shell","toolName":tool,"input":input},
            "state":{"status":"failed","error":{
                "code":"tool_denied","message":"Tool execution denied by approval policy"
            }}
        }),
    )
    .unwrap();
}

fn body(drain: &VibeDrain, index: usize) -> Value {
    let denial = &drain.facts().denials[index];
    assert!(denial.tool_use_id.is_none());
    serde_json::from_str(&denial.body.0).unwrap()
}

#[test]
fn condensed_body_stays_condensed_after_merge_and_retains_conflict_evidence() {
    let mut drain = active();
    let long = "é".repeat(600);
    let input = json!({"command":"ls", "padding":"a".repeat(512 << 10)});
    callback(&mut drain, "e", &long, &long, &input);
    let condensed = body(&drain, 0);
    assert_eq!(condensed["truncated"], true);
    for key in ["tool", "title"] {
        assert_eq!(condensed[key], "é".repeat(512));
    }
    effect(&mut drain, "e", &long, &input);
    assert_eq!(drain.facts().denials.len(), 1);
    let merged = body(&drain, 0);
    for key in [
        "command",
        "tool_input",
        "required_permissions",
        "refusal_text",
    ] {
        assert!(merged.get(key).is_none(), "{key} was restored");
    }
    assert_eq!(merged["truncated"], true);
    assert_eq!(merged["error_code"], "tool_denied");
    assert_eq!(merged["denial_category"], "policy_denied");
    assert!(merged["denial_remedy"].is_string());
    assert!(merged["classification_basis"].is_object());
    answer(&mut drain, "done");
    effect(
        &mut drain,
        "e",
        &long,
        &json!({"command":"ls", "padding":"different"}),
    );
    assert_eq!(drain.facts().denials.len(), 2);
    assert!(drain.facts().summary.is_none());
    assert_eq!(body(&drain, 0), merged);
}

#[test]
fn full_bodies_share_one_turn_budget_and_a_merge_can_exhaust_it() {
    let mut drain = active();
    let input = json!({"command":"ls", "padding":"a".repeat(250 << 10)});
    for id in ["a", "b"] {
        effect(&mut drain, id, "bash", &input);
    }
    callback(&mut drain, "c", "bash", "run", &json!({"command":"ls"}));
    for index in 0..3 {
        assert!(body(&drain, index).get("truncated").is_none());
    }
    let message = "x".repeat(16 << 10);
    line(
        &mut drain,
        json!({
            "type":"effect", "turnId":"t", "sessionId":"s", "id":"c", "title":"run",
            "detail":{"kind":"shell", "toolName":"bash", "input":{"command":"ls"}},
            "state":{"status":"failed","error":{"code":"tool_denied","message":message}}
        }),
    )
    .unwrap();
    assert_eq!(drain.facts().denials.len(), 3);
    assert_eq!(body(&drain, 2)["truncated"], true);
    assert!(body(&drain, 2).get("refusal_text").is_none());
    assert!(
        drain
            .facts()
            .denials
            .iter()
            .map(|d| d.body.0.len())
            .sum::<usize>()
            <= 512 << 10
    );
    start(&mut drain, "s", "next").unwrap();
    assert!(drain.facts().denials.is_empty());
}

#[test]
fn publication_cap_retains_pairing_and_new_refusals_still_withdraw_answers() {
    let mut drain = active();
    let input = json!({"command":"ls"});
    for i in 0..65 {
        callback(&mut drain, &format!("e{i}"), "bash", "run", &input);
    }
    assert_eq!(drain.facts().denials.len(), 64);
    answer(&mut drain, "done");
    effect(&mut drain, "e64", "bash", &input);
    assert_eq!(drain.facts().summary.as_deref(), Some("done"));
    effect(&mut drain, "new", "bash", &input);
    assert!(drain.facts().summary.is_none());
    assert!(!drain.facts().saw_final_message);
    assert_eq!(drain.facts().denials.len(), 64);
}

#[test]
fn record_cap_keeps_known_ids_and_remaps_conflicting_reuse() {
    let mut drain = active();
    let input = json!({"command":"ls"});
    for i in 0..1024 {
        callback(&mut drain, &format!("e{i}"), "bash", "run", &input);
    }
    answer(&mut drain, "last recorded");
    effect(&mut drain, "e1023", "bash", &input);
    assert_eq!(drain.facts().summary.as_deref(), Some("last recorded"));
    callback(&mut drain, "overflow", "bash", "run", &input);
    answer(&mut drain, "overflow was not recorded");
    effect(&mut drain, "overflow", "bash", &input);
    assert!(drain.facts().summary.is_none());
    let conflict = json!({"command":"pwd"});
    callback(&mut drain, "e1023", "bash", "run", &conflict);
    answer(&mut drain, "latest mapping");
    effect(&mut drain, "e1023", "bash", &conflict);
    assert_eq!(drain.facts().summary.as_deref(), Some("latest mapping"));
    assert_eq!(drain.facts().denials.len(), 64);
}

#[test]
fn unusable_session_and_turn_identifiers_fault() {
    for value in ["é".repeat(2049), "bad\u{7f}id".to_owned()] {
        let mut drain = VibeDrain::default();
        assert!(start(&mut drain, &value, "t").is_none());
        assert_eq!(drain.fault().unwrap().start, 0);
        assert_eq!(drain.facts().is_error, Some(true));
        let mut drain = active();
        answer(&mut drain, "done");
        assert!(start(&mut drain, "s", &value).is_none());
        assert!(drain.fault().unwrap().start > 0);
        assert_eq!(drain.facts().is_error, Some(true));
    }
}

#[test]
fn refusal_warning_replaces_the_last_notice_at_capacity() {
    let mut drain = active();
    for i in 0..101 {
        answer(
            &mut drain,
            &format!("<vibe_stop_event>notice {i}</vibe_stop_event>"),
        );
    }
    assert_eq!(drain.facts().notices.len(), 100);
    assert!(drain.facts().notices[99].contains("notice 99<"));
    for (id, command) in [("first", "ls"), ("second", "pwd")] {
        callback(&mut drain, id, "bash", "run", &json!({"command":command}));
        assert_eq!(drain.facts().notices.len(), 100);
        assert!(drain.facts().notices[98].contains("notice 98<"));
        let warning = drain.facts().turn.refusal.as_ref().unwrap();
        assert!(warning.contains(&format!("`{command}`")));
        assert_eq!(&drain.facts().notices[99], warning);
    }
}

#[test]
fn effect_calls_and_results_share_the_remembered_id_budget() {
    let mut drain = active();
    // An escaped character and the quotes count at their stored length.
    let id = format!("{}\u{1}", "a".repeat((1 << 19) - 8));
    let overflow = "b".repeat(64);
    let complete = |drain: &mut VibeDrain, id: &str| {
        line(
            drain,
            json!({
                "type":"effect","turnId":"t","id":id,
                "detail":{"kind":"shell","toolName":"bash","input":{"command":"ls"}},
                "state":{"status":"completed"}
            }),
        )
        .unwrap()
        .events
    };
    assert_eq!(complete(&mut drain, &id).len(), 2);
    assert!(complete(&mut drain, &id).is_empty());
    for _ in 0..2 {
        assert_eq!(complete(&mut drain, &overflow).len(), 2);
    }
}

#[test]
fn stderr_turn_limit_requires_an_exact_line() {
    for stderr in [
        " Stopped: turn_limit",
        "Stopped: turn_limit ",
        "Stopped: turn_limit extra",
        "Stopped: price_limit",
    ] {
        let mut drain = active();
        drain.feed_stderr_line(stderr);
        assert!(!drain.facts().turn.stopped_at_turn_limit, "{stderr:?}");
    }

    let mut drain = active();
    answer(&mut drain, "done");
    drain.feed_stderr_line("Stopped: turn_limit");
    assert!(drain.facts().turn.stopped_at_turn_limit);
    assert!(drain.facts().saw_final_message);
    assert_eq!(drain.facts().summary.as_deref(), Some("done"));
    assert!(drain.facts().notices.is_empty());
}

#[test]
fn stderr_turn_limit_survives_a_later_turn_marker() {
    let mut drain = VibeDrain::default();
    drain.feed_stderr_line("Stopped: turn_limit");
    assert!(drain.facts().turn.stopped_at_turn_limit);
    start(&mut drain, "s", "t").unwrap();
    assert!(drain.facts().turn.stopped_at_turn_limit);
}
