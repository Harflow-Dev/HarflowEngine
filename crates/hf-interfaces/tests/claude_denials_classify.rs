#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `classify_denials` and `categories` over hand-built evidence.
use hf_interfaces::claude_ndjson::{
    DenialEvidence, MEASURED_DENIAL_VERSIONS, categories, classify_denials,
};
use serde_json::{Value, json};

fn evidence(version: Option<&str>, id: Option<&str>, text: Option<&str>) -> DenialEvidence {
    let mut ev = DenialEvidence {
        version: version.map(str::to_owned),
        ..DenialEvidence::default()
    };
    if let Some(id) = id {
        ev.result_ids.insert(id.to_owned());
        if let Some(text) = text {
            ev.error_text.insert(id.to_owned(), text.to_owned());
        }
    }
    ev
}
fn one(denial: Value, ev: &DenialEvidence, prefixes: &[&str]) -> Value {
    classify_denials(&[denial], ev, prefixes).remove(0)
}
fn basis(v: &Value) -> Value {
    v["classification_basis"].clone()
}

#[test]
fn measured_versions() {
    assert_eq!(MEASURED_DENIAL_VERSIONS, ["2.1.310", "2.1.312"]);
}
#[test]
fn unknown_version_comes_first_and_has_no_version_in_its_basis() {
    let ev = evidence(None, Some("t"), Some("Caller rejected this exact action"));
    let out = one(json!({"tool_use_id": "t"}), &ev, &[]);
    assert_eq!(out["denial_category"], "unclassified");
    assert_eq!(basis(&out), json!({"reason": "unknown_version"}));
    assert_eq!(
        out["denial_remedy"],
        "Inspect the refusal text. No remedy is inferred."
    );
}
#[test]
fn unmeasured_versions_report_their_version() {
    for version in ["2.1.309", "2.1.311", "2.1.3100", "mixed", "v2.1.310"] {
        let ev = evidence(
            Some(version),
            Some("t"),
            Some("Caller rejected this exact action"),
        );
        let out = one(json!({"tool_use_id": "t"}), &ev, &[]);
        assert_eq!(
            basis(&out),
            json!({"reason": "unmeasured_version", "claude_code_version": version})
        );
    }
}
#[test]
fn stream_only_when_the_id_is_not_a_result_id() {
    let ev = evidence(
        Some("2.1.310"),
        Some("other"),
        Some("Caller rejected this exact action"),
    );
    for denial in [
        json!({"tool_use_id": "t"}),
        json!({}),
        json!({"tool_use_id": null}),
        json!({"tool_use_id": 5}),
        json!({"tool_use_id": ["other"]}),
    ] {
        let out = one(denial.clone(), &ev, &[]);
        assert_eq!(
            basis(&out),
            json!({"reason": "stream_only", "claude_code_version": "2.1.310"}),
            "{denial}"
        );
    }
}
#[test]
fn no_refusal_text_when_the_result_names_it_but_no_text_was_seen() {
    let ev = evidence(Some("2.1.312"), Some("t"), None);
    let out = one(json!({"tool_use_id": "t"}), &ev, &[]);
    assert_eq!(
        basis(&out),
        json!({"reason": "no_refusal_text", "claude_code_version": "2.1.312"})
    );
}
#[test]
fn bash_approval_text_needs_exactly_version_2_1_310() {
    let text = "Claude requested permissions to use Bash, but you haven't granted it yet.";
    let on_310 = one(
        json!({"tool_use_id": "t"}),
        &evidence(Some("2.1.310"), Some("t"), Some(text)),
        &[],
    );
    assert_eq!(on_310["denial_category"], "approval_required");
    let on_312 = one(
        json!({"tool_use_id": "t"}),
        &evidence(Some("2.1.312"), Some("t"), Some(text)),
        &[],
    );
    assert_eq!(
        basis(&on_312),
        json!({"reason": "unmeasured_text_version", "claude_code_version": "2.1.312"})
    );
    // The other approval text is measured on both versions.
    let other = evidence(
        Some("2.1.312"),
        Some("t"),
        Some("This command requires approval"),
    );
    assert_eq!(
        one(json!({"tool_use_id": "t"}), &other, &[])["denial_category"],
        "approval_required"
    );
}
#[test]
fn unrecognized_text() {
    for text in [
        "",
        "totally different",
        "This command requires approval.",
        "contains brace with quote character",
    ] {
        let ev = evidence(Some("2.1.310"), Some("t"), Some(text));
        let out = one(json!({"tool_use_id": "t"}), &ev, &[]);
        assert_eq!(
            basis(&out),
            json!({"reason": "unrecognized_text", "claude_code_version": "2.1.310"}),
            "{text:?}"
        );
    }
}
#[test]
fn every_category_with_its_detail_and_remedy() {
    let rows = [
        (
            "Permission to use Bash with command ls has been denied.",
            "deny_rule",
            None,
        ),
        ("This command requires approval", "approval_required", None),
        (
            "This Bash command contains multiple operations. The following part requires approval: a\nb",
            "chained_command",
            Some(("part", "a\nb")),
        ),
        (
            "A nested command in this command can't be checked before it runs",
            "unverifiable_command",
            None,
        ),
        (
            "Claude requested permissions to read from /p, which contains a suspicious Windows path pattern that requires manual approval.",
            "path_safety",
            None,
        ),
        (
            "Claude requested permissions to write to /p, but you haven't granted it yet.",
            "outside_working_directory",
            None,
        ),
        ("Caller rejected this exact action", "caller_rejected", None),
        (
            "Harflow refused this action: no_network",
            "harflow_policy_rejected",
            Some(("policy_reason", "no_network")),
        ),
    ];
    let mut remedies = Vec::new();
    for (text, category, extra) in rows {
        let ev = evidence(Some("2.1.310"), Some("t"), Some(text));
        let out = one(json!({"tool_use_id": "t"}), &ev, &[]);
        assert_eq!(out["denial_category"], category, "{text}");
        assert_eq!(
            basis(&out),
            json!({"claude_code_version": "2.1.310", "evidence": "result_event_and_tool_result_text"})
        );
        let keys: Vec<&str> = out
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        match extra {
            Some((key, value)) => assert_eq!(out[key], value, "{text}"),
            None => assert!(
                !keys.contains(&"part") && !keys.contains(&"policy_reason"),
                "{text}"
            ),
        }
        let remedy = out["denial_remedy"].as_str().unwrap().to_owned();
        assert!(!remedy.is_empty());
        remedies.push(remedy);
    }
    remedies.sort();
    remedies.dedup();
    assert_eq!(remedies.len(), 8, "each category has its own remedy");
}
#[test]
fn classification_overrides_and_keeps_existing_denial_fields() {
    let ev = evidence(
        Some("2.1.310"),
        Some("t"),
        Some("Caller rejected this exact action"),
    );
    let denial =
        json!({"tool_use_id": "t", "tool_name": "Write", "denial_category": "stale", "keep": 1});
    let out = one(denial, &ev, &[]);
    assert_eq!(out["denial_category"], "caller_rejected");
    assert_eq!(out["keep"], 1);
    assert_eq!(out["tool_name"], "Write");
}
#[test]
fn non_object_entries_pass_through_unchanged() {
    let ev = evidence(Some("2.1.310"), None, None);
    let input = vec![
        json!("x"),
        json!(5),
        json!(null),
        json!([1]),
        json!({"tool_use_id": "t"}),
    ];
    let out = classify_denials(&input, &ev, &[]);
    assert_eq!(&out[..4], &input[..4]);
    assert_eq!(out[4]["denial_category"], "unclassified");
    assert!(classify_denials(&[], &ev, &[]).is_empty());
}
#[test]
fn harflow_access_deny_requires_bash_and_a_matching_prefix() {
    let text = "Permission to use Bash with command x has been denied.";
    let ev = evidence(Some("2.1.310"), Some("t"), Some(text));
    let denial = |tool: &str, command: Value| json!({"tool_use_id": "t", "tool_name": tool, "tool_input": {"command": command}});
    let marked = |d: Value, prefixes: &[&str]| {
        one(d, &ev, prefixes).get("harflow_access_deny") == Some(&json!(true))
    };
    let bash = |c: &str| denial("Bash", json!(c));
    assert!(marked(bash("git push"), &["git push"]));
    assert!(marked(bash("git push -f"), &["git push"]));
    assert!(marked(bash("git push"), &["x", "git push"]));
    assert!(marked(bash("git push"), &["git"]));
    assert!(!marked(bash("git pusher"), &["git push"]));
    assert!(!marked(bash("git"), &["git push"]));
    assert!(!marked(bash("git\tpush"), &["git"]));
    assert!(!marked(bash("git push"), &[]));
    assert!(!marked(denial("Read", json!("git push")), &["git push"]));
    assert!(!marked(denial("bash", json!("git push")), &["git push"]));
    assert!(!marked(denial("Bash", json!(5)), &["git push"]));
    assert!(!marked(denial("Bash", json!(null)), &["git push"]));
    assert!(!marked(
        json!({"tool_use_id": "t", "tool_name": "Bash"}),
        &["git push"]
    ));
    assert!(!marked(
        json!({"tool_use_id": "t", "tool_name": "Bash", "tool_input": "git push"}),
        &["git push"]
    ));
}
#[test]
fn harflow_access_deny_is_only_for_deny_rule_category() {
    let ev = evidence(
        Some("2.1.310"),
        Some("t"),
        Some("This command requires approval"),
    );
    let d = json!({"tool_use_id": "t", "tool_name": "Bash", "tool_input": {"command": "git push"}});
    assert!(
        one(d, &ev, &["git push"])
            .get("harflow_access_deny")
            .is_none()
    );
}
#[test]
fn categories_are_distinct_in_first_seen_order() {
    let items = vec![
        json!({"denial_category": "b"}),
        json!({"denial_category": "a"}),
        json!({"denial_category": "b"}),
        json!({"x": 1}),
        json!("str"),
        json!({"denial_category": 5}),
        json!({"denial_category": "c"}),
        json!({"denial_category": "a"}),
    ];
    assert_eq!(categories(&items), vec!["b", "a", "c"]);
    assert!(categories(&[]).is_empty());
}
