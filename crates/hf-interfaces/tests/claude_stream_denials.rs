#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Tool-error evidence and denial union kept by `ClaudeStreamDecoder`, and its classification.
mod claude_stream_support;
use claude_stream_support::*;
use hf_domain::stream_observation::StreamRecord;
use serde_json::json;

#[test]
fn every_measured_text_classifies_end_to_end() {
    let rows = [
        (DENY, "deny_rule", None),
        (APPROVAL, "approval_required", None),
        (
            "Claude requested permissions to use Bash, but you haven't granted it yet.",
            "approval_required",
            None,
        ),
        (
            "This Bash command contains multiple operations. The following part requires approval: rm -rf x",
            "chained_command",
            Some(("part", "rm -rf x")),
        ),
        (
            "A nested command in this command can't be checked before it runs",
            "unverifiable_command",
            None,
        ),
        (
            "Claude requested permissions to read from C:\\a, which contains a suspicious Windows path pattern that requires manual approval.",
            "path_safety",
            None,
        ),
        (
            "Claude requested permissions to write to /etc/x, but you haven't granted it yet.",
            "outside_working_directory",
            None,
        ),
        ("Caller rejected this exact action", "caller_rejected", None),
        (
            "Harflow refused this action: path_outside_repo",
            "harflow_policy_rejected",
            Some(("policy_reason", "path_outside_repo")),
        ),
    ];
    for (text, category, extra) in rows {
        let d = flow("2.1.310", text);
        assert_eq!(d["denial_category"], category, "{text}");
        assert_eq!(
            d["classification_basis"],
            json!({"claude_code_version": "2.1.310", "evidence": "result_event_and_tool_result_text"})
        );
        assert!(d["denial_remedy"].as_str().is_some_and(|r| !r.is_empty()));
        assert_eq!(d["reason"], text);
        assert_eq!(d["source"], "harness_tool_refusal");
        assert_eq!(d["tool_name"], "Bash");
        assert_eq!(d["tool_input"], json!({"command": "git push"}));
        if let Some((key, value)) = extra {
            assert_eq!(d[key], value, "{text}");
        } else {
            assert!(d.get("part").is_none() && d.get("policy_reason").is_none());
        }
    }
}
#[test]
fn classification_reasons_by_evidence() {
    // No version observed.
    let mut d = decoder();
    commit(&mut d, &tool_error("t1", json!(APPROVAL)));
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let c = first(&d);
    assert_eq!(c["denial_category"], "unclassified");
    assert_eq!(
        c["classification_basis"],
        json!({"reason": "unknown_version"})
    );
    // Unmeasured and mixed versions.
    for version in ["2.1.309", "2.1.311", "3.0.0"] {
        let c = flow(version, APPROVAL);
        assert_eq!(
            c["classification_basis"],
            json!({"reason": "unmeasured_version", "claude_code_version": version})
        );
    }
    // A text on the other measured version.
    assert_eq!(
        flow("2.1.312", APPROVAL)["denial_category"],
        "approval_required"
    );
    // Text that no matcher recognises.
    let c = flow("2.1.310", "something else entirely");
    assert_eq!(
        c["classification_basis"],
        json!({"reason": "unrecognized_text", "claude_code_version": "2.1.310"})
    );
    // The legacy marker is recorded but unclassified.
    let c = flow("2.1.310", "contains brace with quote character in x");
    assert_eq!(c["classification_basis"]["reason"], "unrecognized_text");
}
#[test]
fn bash_approval_text_is_unmeasured_on_2_1_312() {
    let text = "Claude requested permissions to use Bash, but you haven't granted it yet.";
    let c = flow("2.1.312", text);
    assert_eq!(c["denial_category"], "unclassified");
    assert_eq!(
        c["classification_basis"],
        json!({"reason": "unmeasured_text_version", "claude_code_version": "2.1.312"})
    );
    assert_eq!(
        flow("2.1.310", text)["denial_category"],
        "approval_required"
    );
}
#[test]
fn mixed_versions_are_unmeasured() {
    let mut d = versioned("2.1.310");
    commit(&mut d, &init("2.1.312"));
    commit(&mut d, &tool_error("t1", json!(APPROVAL)));
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t1"}]})),
    );
    let c = first(&d);
    assert_eq!(
        c["classification_basis"],
        json!({"reason": "unmeasured_version", "claude_code_version": "mixed"})
    );
}
#[test]
fn stream_only_when_the_result_does_not_name_the_denial() {
    let mut d = versioned("2.1.310");
    commit(&mut d, &tool_error("t1", json!(APPROVAL)));
    commit(&mut d, &result(json!({"permission_denials": []})));
    let c = first(&d);
    assert_eq!(
        c["classification_basis"],
        json!({"reason": "stream_only", "claude_code_version": "2.1.310"})
    );
    // Before any result at all it is stream-only too.
    let mut d = versioned("2.1.310");
    commit(&mut d, &tool_error("t1", json!(APPROVAL)));
    assert_eq!(
        d.classified_denials(&[])[0]["classification_basis"]["reason"],
        "stream_only"
    );
}
#[test]
fn no_refusal_text_when_only_the_result_knows_the_denial() {
    let mut d = versioned("2.1.310");
    commit(
        &mut d,
        &result(json!({"permission_denials": [{"tool_use_id": "t9", "tool_name": "Bash"}]})),
    );
    let c = first(&d);
    assert_eq!(
        c["classification_basis"],
        json!({"reason": "no_refusal_text", "claude_code_version": "2.1.310"})
    );
    assert_eq!(c["tool_name"], "Bash");
}
#[test]
fn denial_without_a_string_id_is_stream_only() {
    let mut d = versioned("2.1.310");
    commit(
        &mut d,
        &result(
            json!({"permission_denials": [{"tool_name": "Bash"}, {"tool_use_id": 7}, {"tool_use_id": ""}]}),
        ),
    );
    let all = d.classified_denials(&[]);
    assert_eq!(all.len(), 3);
    for c in all {
        assert_eq!(c["classification_basis"]["reason"], "stream_only");
    }
}
#[test]
fn harness_refusal_emits_denials_with_tool_context() {
    let mut d = decoder();
    commit(&mut d, &tool_use("t1", "Bash", json!({"command": "ls"})));
    let decoded = commit(&mut d, &tool_error("t1", json!(APPROVAL)));
    let bodies = denial_bodies(&decoded.stream).expect("denials record");
    assert_eq!(
        bodies,
        vec![json!({
            "tool_name": "Bash", "tool_input": {"command": "ls"}, "tool_use_id": "t1",
            "reason": APPROVAL, "source": "harness_tool_refusal",
        })]
    );
    let Some(StreamRecord::Denials(all)) = decoded
        .stream
        .iter()
        .find(|r| matches!(r, StreamRecord::Denials(_)))
    else {
        panic!("no denials");
    };
    assert_eq!(all[0].tool_use_id.as_deref(), Some("t1"));
}
#[test]
fn refusal_for_an_unknown_tool_use_has_no_tool_context() {
    let mut d = decoder();
    let decoded = commit(&mut d, &tool_error("nope", json!(APPROVAL)));
    let bodies = denial_bodies(&decoded.stream).unwrap();
    assert_eq!(bodies[0].get("tool_name"), None);
    assert_eq!(bodies[0].get("tool_input"), None);
    assert_eq!(bodies[0]["tool_use_id"], "nope");
}
#[test]
fn non_refusal_errors_and_clean_results_record_no_denial() {
    let mut d = decoder();
    let decoded = commit(&mut d, &tool_error("t1", json!("File not found")));
    assert!(denial_bodies(&decoded.stream).is_none());
    let ok = user(json!([{"type": "tool_result", "tool_use_id": "t1", "content": APPROVAL}]));
    assert!(denial_bodies(&commit(&mut d, &ok).stream).is_none());
    let falsy = user(
        json!([{"type": "tool_result", "tool_use_id": "t1", "is_error": 0, "content": APPROVAL}]),
    );
    assert!(denial_bodies(&commit(&mut d, &falsy).stream).is_none());
    assert!(d.classified_denials(&[]).is_empty());
}
#[test]
fn error_content_forms() {
    // A list of blocks is joined from its text blocks.
    let mut d = decoder();
    let content = json!([{"type": "text", "text": "This command "}, {"type": "image"}, {"type": "text", "text": "requires approval"}]);
    let decoded = commit(&mut d, &tool_error("t1", content));
    assert!(denial_bodies(&decoded.stream).is_some());
    // A non-string, non-list content never records a refusal or text.
    let mut d = decoder();
    for content in [json!(5), json!(null), json!({"text": APPROVAL})] {
        assert!(denial_bodies(&commit(&mut d, &tool_error("t1", content)).stream).is_none());
    }
}
#[test]
fn legacy_marker_is_a_refusal_case_insensitively() {
    let mut d = decoder();
    for text in [
        "THIS COMMAND REQUIRES APPROVAL for x",
        "Error: Contains Brace With Quote Character",
    ] {
        assert!(
            denial_bodies(&commit(&mut d, &tool_error("t1", json!(text))).stream).is_some(),
            "{text}"
        );
    }
}
