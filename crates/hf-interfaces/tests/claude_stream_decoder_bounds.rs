#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Aggregate evidence and decoder work bounds.
mod claude_stream_support;
use claude_stream_support::*;
use serde_json::json;

#[test]
fn tool_context_aggregate_budget_rejects_later_context() {
    let mut d = versioned("2.1.310");
    let blocks: Vec<_> = (0..140)
        .map(|i| {
            json!({
                "type": "tool_use",
                "id": format!("t{i:03}"),
                "name": "Bash",
                "input": {"command": "x".repeat(4000)}
            })
        })
        .collect();
    commit(&mut d, &assistant(json!(blocks)));
    let decoded = commit(&mut d, &tool_error("t139", json!(DENY)));
    let bodies = denial_bodies(&decoded.stream).unwrap();
    assert!(bodies[0].get("tool_input").is_none());
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t139"}]})),
    );
    assert_eq!(first(&d)["denial_category"], "deny_rule");
    assert!(first(&d).get("harflow_access_deny").is_none());
}

#[test]
fn tool_error_text_aggregate_budget_leaves_later_ids_unclassified() {
    let mut d = versioned("2.1.310");
    let text = "x".repeat(4096);
    for i in 0..160 {
        commit(&mut d, &tool_error(&format!("t{i:03}"), json!(text)));
    }
    let denials: Vec<_> = (0..160)
        .map(|i| json!({"tool_use_id": format!("t{i:03}")}))
        .collect();
    commit(&mut d, &result(json!({"permission_denials": denials})));
    let all = d.classified_denials(&[]);
    assert_eq!(all.len(), 160);
    for (i, denial) in all.iter().enumerate() {
        if i < 126 {
            assert_eq!(
                denial["classification_basis"]["reason"],
                "unrecognized_text"
            );
        } else {
            assert_eq!(denial["classification_basis"]["reason"], "no_refusal_text");
        }
    }
}
#[test]
fn rejected_denial_replacement_preserves_body_without_witnessing_id() {
    let mut d = versioned("2.1.310");
    let refused = commit(&mut d, &tool_error("t1", json!(APPROVAL)));
    let before = denial_bodies(&refused.stream).unwrap()[0].clone();
    let result = commit(
        &mut d,
        &result(json!({"permission_denials": [{
            "tool_use_id": "t1",
            "payload": "x".repeat(300_000)
        }]})),
    );
    let after = denial_bodies(&result.stream).unwrap()[0].clone();
    assert_eq!(after, before);
    assert!(result.stream.iter().any(|r| matches!(r,
        hf_domain::stream_observation::StreamRecord::Notice(n)
            if n == "Permission denial details exceeded the decoder limit.")));
    let classified = first(&d);
    assert_eq!(classified["classification_basis"]["reason"], "stream_only");
}

#[test]
fn repeated_large_denial_updates_hit_the_per_line_work_cap() {
    let entries: Vec<_> = (0..256)
        .map(|i| {
            json!({
                "tool_use_id": "t1",
                "reason": "x".repeat(8192),
                "update_index": i
            })
        })
        .collect();
    let mut work = 0;
    let mut admitted = 0;
    for entry in &entries {
        let bytes = serde_json::to_vec(entry).unwrap().len();
        if work + bytes > 1024 * 1024 {
            break;
        }
        work += bytes;
        admitted += 1;
    }
    assert!(admitted < entries.len());
    let mut d = decoder();
    let decoded = commit(&mut d, &result(json!({"permission_denials": entries})));
    assert!(decoded.stream.iter().any(|r| matches!(r,
        hf_domain::stream_observation::StreamRecord::Notice(n)
            if n == "Permission denial details exceeded the decoder limit.")));
    let bodies = denial_bodies(&decoded.stream).unwrap();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["update_index"], admitted - 1);
}

#[test]
fn witness_byte_budget_keeps_prior_witnesses_and_all_denial_bodies() {
    let ids: Vec<_> = (0..8).map(|i| format!("{i}{}", "x".repeat(4095))).collect();
    assert!(ids.iter().all(|id| id.len() == 4096));
    let entries: Vec<_> = ids
        .iter()
        .map(|id| json!({"tool_use_id": id, "reason": "provider"}))
        .collect();
    let mut d = versioned("2.1.310");
    let decoded = commit(&mut d, &result(json!({"permission_denials": entries})));
    assert!(decoded.stream.iter().any(|r| matches!(r,
        hf_domain::stream_observation::StreamRecord::Notice(n)
            if n == "Permission denial details exceeded the decoder limit.")));
    let facts = decoded
        .stream
        .iter()
        .find_map(|r| match r {
            hf_domain::stream_observation::StreamRecord::Result(facts) => Some(facts),
            _ => None,
        })
        .unwrap();
    assert_eq!(facts.denial_ids, ids[..7]);
    let bodies = denial_bodies(&decoded.stream).unwrap();
    assert_eq!(bodies.len(), 8);
    let classified = d.classified_denials(&[]);
    assert_eq!(classified.len(), 8);
    assert_eq!(classified[7]["tool_use_id"], ids[7]);
    assert_eq!(
        classified[7]["classification_basis"]["reason"],
        "stream_only"
    );
}

#[test]
fn repeated_small_tool_results_charge_prior_large_body_work() {
    let mut d = decoder();
    commit(
        &mut d,
        &result(json!({"permission_denials": [{
            "tool_use_id": "t1",
            "payload": "x".repeat(100_000)
        }]})),
    );
    let blocks: Vec<_> = (0..8)
        .map(|_| {
            json!({
                "type": "tool_result",
                "tool_use_id": "t1",
                "is_error": true,
                "content": DENY
            })
        })
        .collect();
    let decoded = commit(&mut d, &user(json!(blocks)));
    assert!(decoded.stream.iter().any(|r| matches!(r,
        hf_domain::stream_observation::StreamRecord::Notice(n)
            if n == "Permission denial details exceeded the decoder limit.")));
    let bodies = denial_bodies(&decoded.stream).unwrap();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["payload"].as_str().unwrap().len(), 100_000);
    assert_eq!(bodies[0]["reason"], DENY);
}
