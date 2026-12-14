#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Denial union, evidence caps and commit/rollback of `ClaudeStreamDecoder`.
mod claude_stream_support;
use claude_stream_support::*;
use hf_application::backend_stream::StreamDecoder;
use hf_interfaces::claude_ndjson::ClaudeStreamDecoder;
use serde_json::{Value, json};

#[test]
fn denial_union_merge_order_by_tool_use_id() {
    let mut d = versioned("2.1.310");
    commit(&mut d, &tool_use("b", "Bash", json!({"command": "x"})));
    commit(&mut d, &tool_error("b", json!(APPROVAL)));
    commit(&mut d, &tool_error("c", json!(DENY)));
    let decoded = commit(
        &mut d,
        &result(json!({"permission_denials": [
            {"tool_use_id": "a", "tool_name": "Read"},
            {"tool_use_id": "b", "reason": "overridden", "extra": 1},
            {"tool_use_id": "a", "later": true},
        ]})),
    );
    let bodies = denial_bodies(&decoded.stream).unwrap();
    let ids: Vec<_> = bodies
        .iter()
        .map(|b| b["tool_use_id"].as_str().unwrap())
        .collect();
    // First-seen order: stream refusals b, c, then the result's new entry a.
    assert_eq!(ids, vec!["b", "c", "a"]);
    // Later duplicates merge over earlier ones.
    assert_eq!(bodies[0]["reason"], "overridden");
    assert_eq!(bodies[0]["extra"], 1);
    assert_eq!(bodies[0]["tool_name"], "Bash");
    assert_eq!(bodies[0]["source"], "harness_tool_refusal");
    assert_eq!(
        bodies[2],
        json!({"tool_use_id": "a", "tool_name": "Read", "later": true})
    );
}
#[test]
fn denial_union_dedupes_entries_without_an_id_by_content() {
    let mut d = decoder();
    let decoded = commit(
        &mut d,
        &result(json!({"permission_denials": [
            "x", "x", {"k": 1}, {"k": 1}, {"k": 2}, {"tool_use_id": ""}, {"tool_use_id": ""}, 5, 5, null, null,
        ]})),
    );
    let bodies = denial_bodies(&decoded.stream).unwrap();
    assert_eq!(
        bodies,
        vec![
            json!("x"),
            json!({"k": 1}),
            json!({"k": 2}),
            json!({"tool_use_id": ""}),
            json!(5),
            json!(null)
        ]
    );
    // Non-object entries pass classification through untouched.
    let mut d = versioned("2.1.310");
    commit(&mut d, &result(json!({"permission_denials": ["x", 5]})));
    assert_eq!(d.classified_denials(&[]), vec![json!("x"), json!(5)]);
}
#[test]
fn rollback_discards_tool_error_evidence_and_denials() {
    let mut d = versioned("2.1.310");
    decode(&mut d, &tool_error("t1", json!(APPROVAL))).unwrap();
    // Staged state is visible before the decision.
    assert_eq!(d.classified_denials(&[]).len(), 1);
    d.rollback();
    assert!(d.classified_denials(&[]).is_empty());
    // Without the dropped text the later result has nothing to classify with.
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let c = first(&d);
    assert_eq!(c["classification_basis"]["reason"], "no_refusal_text");
}
#[test]
fn commit_keeps_tool_error_evidence_and_denials() {
    let mut d = versioned("2.1.310");
    decode(&mut d, &tool_error("t1", json!(APPROVAL))).unwrap();
    d.commit();
    assert_eq!(d.classified_denials(&[]).len(), 1);
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let all = d.classified_denials(&[]);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["denial_category"], "approval_required");
}
#[test]
fn decoding_the_next_line_without_deciding_drops_the_previous_one() {
    let mut d = versioned("2.1.310");
    decode(&mut d, &tool_error("t1", json!(APPROVAL))).unwrap();
    decode(&mut d, &json!({"type": "mystery"})).unwrap();
    d.commit();
    assert!(d.classified_denials(&[]).is_empty());
}
#[test]
fn tool_error_text_keeps_the_first_256_ids() {
    let mut d = versioned("2.1.310");
    for i in 0..300 {
        commit(
            &mut d,
            &tool_error(&format!("t{i}"), json!("Caller rejected this exact action")),
        );
    }
    let named: Vec<Value> = (0..300)
        .map(|i| json!({"tool_use_id": format!("t{i}")}))
        .collect();
    commit(&mut d, &result(json!({"permission_denials": named})));
    let all = d.classified_denials(&[]);
    assert_eq!(all.len(), 256);
    for (i, c) in all.iter().enumerate() {
        assert_eq!(c["tool_use_id"], format!("t{i}"));
        assert_eq!(c["denial_category"], "caller_rejected", "t{i}");
    }
}

#[test]
fn tool_error_text_for_a_stored_id_is_updated_at_the_cap() {
    let mut d = versioned("2.1.310");
    for i in 0..256 {
        commit(&mut d, &tool_error(&format!("t{i}"), json!("first text")));
    }
    commit(
        &mut d,
        &tool_error("t0", json!("Caller rejected this exact action")),
    );
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t0"}]})),
    );
    let c = d.classified_denials(&[]);
    let t0 = c.iter().find(|x| x["tool_use_id"] == "t0").unwrap();
    assert_eq!(t0["denial_category"], "caller_rejected");
}
#[test]
fn tool_error_text_is_capped_at_4096_characters() {
    let build = |total: usize| {
        let prefix = "Permission to use Bash with command ";
        let suffix = " has been denied.";
        let fill = total - prefix.len() - suffix.len();
        format!("{prefix}{}{suffix}", "é".repeat(fill))
    };
    let fits = build(4096);
    assert_eq!(fits.chars().count(), 4096);
    assert_eq!(flow("2.1.310", &fits)["denial_category"], "deny_rule");
    let cut = build(4097);
    assert_eq!(cut.chars().count(), 4097);
    assert_eq!(
        flow("2.1.310", &cut)["classification_basis"]["reason"],
        "no_refusal_text"
    );
}

#[test]
fn oversized_tool_context_cannot_attribute_a_prefix_denial() {
    let mut d = versioned("2.1.310");
    let input = json!({"command": format!("git push {}", "x".repeat(9000))});
    commit(&mut d, &tool_use("t1", "Bash", input));
    let decoded = commit(&mut d, &tool_error("t1", json!(DENY)));
    let body = &denial_bodies(&decoded.stream).unwrap()[0];
    assert_eq!(body["tool_input"]["__harflow_incomplete"], true);
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let classified = first(&d);
    assert_eq!(classified["denial_category"], "deny_rule");
    assert!(classified.get("harflow_access_deny").is_none());
}

#[test]
fn replacing_context_invalidates_stale_harflow_prefix_evidence() {
    let mut d = versioned("2.1.310");
    commit(
        &mut d,
        &tool_use("t1", "Bash", json!({"command": "git push"})),
    );
    commit(&mut d, &tool_error("t1", json!(DENY)));
    commit(
        &mut d,
        &tool_use("t1", "Bash", json!({"command": "x".repeat(9000)})),
    );
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let classified = first(&d);
    assert_eq!(classified["denial_category"], "unclassified");
    assert_eq!(
        classified["classification_basis"]["reason"],
        "no_refusal_text"
    );
}

#[test]
fn incomplete_context_blocks_prefix_attribution_for_a_fresh_refusal() {
    let mut d = versioned("2.1.310");
    commit(
        &mut d,
        &tool_use("t1", "Bash", json!({"command": "x".repeat(9000)})),
    );
    commit(&mut d, &tool_error("t1", json!(DENY)));
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let classified = first(&d);
    assert_eq!(classified["denial_category"], "deny_rule");
    assert!(classified.get("harflow_access_deny").is_none());
}

#[test]
fn non_string_error_content_invalidation_obeys_commit_and_rollback() {
    let invalidation = user(json!([{
        "type": "tool_result",
        "tool_use_id": "t1",
        "is_error": true,
        "content": null
    }]));
    let start = || {
        let mut d = versioned("2.1.310");
        commit(
            &mut d,
            &tool_use("t1", "Bash", json!({"command": "git push"})),
        );
        commit(&mut d, &tool_error("t1", json!(DENY)));
        d
    };

    let mut rolled_back = start();
    decode(&mut rolled_back, &invalidation).unwrap();
    rolled_back.rollback();
    commit(
        &mut rolled_back,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let classified = rolled_back.classified_denials(&["git push"]);
    assert_eq!(classified[0]["denial_category"], "deny_rule");
    assert_eq!(classified[0]["harflow_access_deny"], true);

    let mut committed = start();
    commit(&mut committed, &invalidation);
    commit(
        &mut committed,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let classified = first(&committed);
    assert_eq!(
        classified["classification_basis"]["reason"],
        "no_refusal_text"
    );
    assert!(classified.get("harflow_access_deny").is_none());
}

#[test]
fn denial_overflow_notice_and_fallback_follow_commit_and_rollback() {
    let oversized = result(json!({"permission_denials": [{
        "tool_use_id": "t1",
        "payload": "x".repeat(300_000)
    }]}));
    let mut d = versioned("2.1.310");
    let staged = decode(&mut d, &oversized).unwrap();
    assert!(staged.stream.iter().any(|r| matches!(r,
        hf_domain::stream_observation::StreamRecord::Notice(n)
            if n == "Permission denial details exceeded the decoder limit.")));
    let fallback = first(&d);
    assert_eq!(
        fallback["classification_basis"]["reason"],
        "denial_evidence_limit"
    );
    assert_eq!(fallback["denial_category"], "unclassified");
    assert!(fallback.get("tool_use_id").is_none());
    d.rollback();
    assert!(d.classified_denials(&[]).is_empty());

    let committed = commit(&mut d, &oversized);
    assert!(committed.stream.iter().any(|r| matches!(r,
        hf_domain::stream_observation::StreamRecord::Notice(n)
            if n == "Permission denial details exceeded the decoder limit.")));
    assert_eq!(
        first(&d)["classification_basis"]["reason"],
        "denial_evidence_limit"
    );
}

#[test]
fn provider_cannot_supply_derived_harflow_access_deny() {
    let mut d = versioned("2.1.310");
    commit(
        &mut d,
        &result(json!({"permission_denials": [{
            "tool_use_id": "t1",
            "harflow_access_deny": true
        }]})),
    );
    let classified = first(&d);
    assert!(classified.get("harflow_access_deny").is_none());
}

#[test]
fn tool_use_inputs_are_remembered_per_id_and_overwritten() {
    let mut d = decoder();
    commit(&mut d, &tool_use("t1", "Bash", json!({"command": "first"})));
    commit(
        &mut d,
        &tool_use("t1", "Bash", json!({"command": "second"})),
    );
    let decoded = commit(&mut d, &tool_error("t1", json!(APPROVAL)));
    let bodies = denial_bodies(&decoded.stream).unwrap();
    assert_eq!(bodies[0]["tool_input"], json!({"command": "second"}));
}
#[test]
fn harflow_access_deny_marks_deny_rule_for_denied_prefixes() {
    let build = |command: &str, tool: &str| {
        let mut d = versioned("2.1.310");
        commit(&mut d, &tool_use("t1", tool, json!({"command": command})));
        commit(&mut d, &tool_error("t1", json!(DENY)));
        commit(
            &mut d,
            &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
        );
        d
    };
    let marked = |d: &ClaudeStreamDecoder, prefixes: &[&str]| {
        d.classified_denials(prefixes)[0].get("harflow_access_deny") == Some(&json!(true))
    };
    let d = build("git push", "Bash");
    assert!(marked(&d, &["git push"]));
    assert!(marked(&d, &["rm", "git push"]));
    assert!(!marked(&d, &[]));
    assert!(marked(&d, &["git"]));
    assert!(!marked(&d, &["git p"]));
    assert!(!marked(&d, &["git push origin"]));
    let d = build("git push origin main", "Bash");
    assert!(marked(&d, &["git push"]));
    let d = build("git pushx", "Bash");
    assert!(!marked(&d, &["git push"]));
    let d = build("git push", "Write");
    assert!(!marked(&d, &["git push"]));
}
#[test]
fn unrendered_counter_and_version_survive_a_rolled_back_result() {
    let mut d = versioned("2.1.310");
    d.note_unrendered(2);
    commit(&mut d, &result(json!({})));
    assert!(decode(&mut d, &result(json!({}))).is_err());
    d.rollback();
    assert_eq!(d.unrendered_events(), 2);
    assert_eq!(d.claude_code_version(), Some("2.1.310"));
}
