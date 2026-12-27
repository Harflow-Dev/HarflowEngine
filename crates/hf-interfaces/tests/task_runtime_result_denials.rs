#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Canonical ordinary result denial disclosure and byte-budget boundaries.
use hf_application::{
    task_lifecycle::InitialProjectionFacts, task_runtime::TerminalProjectionFacts,
};
use hf_domain::{task_lifecycle::ExecutionObservation, task_read::TaskId};
use hf_interfaces::task_runtime::{
    ResultDenialReport, task_finished_observed, task_finished_with_denials,
    terminal_projection_with_denials, terminal_projection_with_intent,
};
use serde_json::{Value, json};

const R07: &[u8] = include_bytes!("fixtures/claude_fake_r07_permission_denied/stdout.jsonl");
const CAP: usize = 16_384;

fn facts<'a>(task: &'a TaskId, title: &'a str) -> TerminalProjectionFacts<'a> {
    TerminalProjectionFacts {
        initial: InitialProjectionFacts {
            task,
            backend: "claude",
            repo_path: "/workspace/repo",
            session_id: Some("123e4567-e89b-42d3-a456-426614174000"),
            status: "completed",
            started_at: "2026-01-10T10:00:00+00:00",
            title: Some(title),
            model: None,
            continuation_of: None,
            chain_root: None,
        },
        exit_code: 0,
        finished_at: "2026-01-10T10:05:00+00:00",
        output_drained: true,
        launch_metadata: None,
    }
}

fn task() -> TaskId {
    TaskId::new("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into()).unwrap()
}

fn result(list: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "type":"result", "subtype":"success", "is_error":false,
        "session_id":"s1", "permission_denials":list
    }))
    .unwrap()
}

fn report(list: Value, version: Option<&str>) -> ResultDenialReport {
    ResultDenialReport::from_result_line(&result(list), version).unwrap()
}

fn entries(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|i| {
                json!({
                    "tool_use_id":format!("id{i}"), "tool_name":"Read",
                    "tool_input":{"path":"private"}, "denial_category":"forged"
                })
            })
            .collect(),
    )
}

fn entry(id: &str, name: &str, reason: &str, version: Option<&str>) -> Value {
    let mut basis = json!({"reason":reason});
    if let Some(version) = version {
        basis["claude_code_version"] = json!(version);
    }
    json!({"tool_use_id":id, "tool_name":name, "denial_category":"unclassified",
        "denial_remedy":"Inspect the refusal text. No remedy is inferred.",
        "classification_basis":basis})
}

fn event_entry(mut entry: Value) -> Value {
    entry
        .as_object_mut()
        .unwrap()
        .remove("classification_basis");
    entry
}

fn decode(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

#[test]
fn pinned_r07_matches_independent_canonical_bytes() {
    let line = std::str::from_utf8(R07).unwrap().lines().nth(66).unwrap();
    let report = ResultDenialReport::from_result_line(line.as_bytes(), Some("2.1.322")).unwrap();
    let task = task();
    let facts = facts(&task, "Initial task");
    let expected = entry(
        "toolu_SCRUBBED0002",
        "Read",
        "unmeasured_version",
        Some("2.1.322"),
    );
    let (base, _) = terminal_projection_with_intent(&facts, None, Some("done")).unwrap();
    let mut header = decode(&base);
    header["permission_denials"] = json!([expected.clone()]);
    header["denial_categories"] = json!(["unclassified"]);
    let expected_bytes = serde_json::to_vec(&header).unwrap();
    let (h, s) = terminal_projection_with_denials(&facts, Some("done"), &report).unwrap();
    assert_eq!(h, expected_bytes);
    assert_eq!(s, expected_bytes);

    let observation = ExecutionObservation::default();
    let mut event = decode(&task_finished_observed(&facts, 7, &observation).unwrap());
    event["permission_denials"] = json!([event_entry(expected)]);
    event["denial_categories"] = json!(["unclassified"]);
    event["denials_omitted"] = json!(0);
    let actual = task_finished_with_denials(&facts, 7, &observation, &report).unwrap();
    assert_eq!(actual, serde_json::to_vec(&event).unwrap());
}

#[test]
fn identity_versions_duplicates_and_malformed_entries() {
    let task = task();
    let facts = facts(&task, "title");
    for (version, reason) in [
        (None, "unknown_version"),
        (Some("2.1.310"), "denial_evidence_limit"),
        (Some("2.1.312"), "denial_evidence_limit"),
        (Some("2.1.322"), "unmeasured_version"),
    ] {
        let list = json!([
            {"tool_use_id":"a","tool_name":"Read","tool_input":"secret"},
            null, {"tool_use_id":"b","tool_name":"Write"},
            {"tool_use_id":"a","tool_name":"Edit","source":"harness_tool_refusal"},
            {"tool_use_id":"","tool_name":"Read"},
            {"tool_use_id":"bad\n","tool_name":"Read"},
            {"tool_use_id":"界".repeat(201),"tool_name":"Read"},
            {"tool_use_id":"a","tool_name":null}
        ]);
        let report = report(list, version);
        let (h, _) = terminal_projection_with_denials(&facts, None, &report).unwrap();
        let doc = decode(&h);
        assert_eq!(
            doc["permission_denials"],
            json!([
                entry("a", "Edit", reason, version),
                entry("b", "Write", reason, version)
            ])
        );
        assert!(
            doc["notices"]
                .as_array()
                .unwrap()
                .contains(&json!("Denial entries omitted: 5."))
        );
        let event = decode(
            &task_finished_with_denials(&facts, 7, &ExecutionObservation::default(), &report)
                .unwrap(),
        );
        assert_eq!(event["denials_omitted"], 5);
        assert_eq!(
            event["permission_denials"],
            json!([
                event_entry(entry("a", "Edit", reason, version)),
                event_entry(entry("b", "Write", reason, version))
            ])
        );
    }
}

#[test]
fn list_absence_invalidity_and_identity_boundaries() {
    let task = task();
    let facts = facts(&task, "title");
    let baseline = terminal_projection_with_intent(&facts, None, None).unwrap();
    for list in [Value::Null, json!([])] {
        let r = report(list, None);
        assert_eq!(
            terminal_projection_with_denials(&facts, None, &r).unwrap(),
            baseline
        );
    }
    let invalid = report(json!({"tool_use_id":"a","tool_name":"Read"}), None);
    let (h, _) = terminal_projection_with_denials(&facts, None, &invalid).unwrap();
    let doc = decode(&h);
    assert!(
        doc["notices"]
            .as_array()
            .unwrap()
            .contains(&json!("Denial report unavailable."))
    );
    assert_eq!(doc["permission_denials"], json!([]));
    assert_eq!(doc["denial_categories"], json!([]));
    let observation = ExecutionObservation::default();
    assert_eq!(
        task_finished_with_denials(&facts, 7, &observation, &invalid).unwrap(),
        task_finished_observed(&facts, 7, &observation).unwrap()
    );

    let r = report(
        json!([
            {"tool_use_id":"界".repeat(200),"tool_name":"🙂".repeat(200)},
            {"tool_use_id":"界".repeat(201),"tool_name":"Read"},
            {"tool_use_id":"x","tool_name":"\u{0000}"}
        ]),
        None,
    );
    let (h, _) = terminal_projection_with_denials(&facts, None, &r).unwrap();
    let doc = decode(&h);
    assert_eq!(doc["permission_denials"].as_array().unwrap().len(), 1);
    assert!(
        doc["notices"]
            .as_array()
            .unwrap()
            .contains(&json!("Denial entries omitted: 2."))
    );
}

#[test]
fn entry_and_document_caps_keep_counts_and_presence() {
    let task = task();
    let facts = facts(&task, "title");
    for count in [1, 32, 33, 128] {
        let r = report(entries(count), Some("2.1.310"));
        let (h, s) = terminal_projection_with_denials(&facts, Some("done"), &r).unwrap();
        let event =
            task_finished_with_denials(&facts, 7, &ExecutionObservation::default(), &r).unwrap();
        assert_eq!(h, s);
        assert!(h.len() <= CAP && event.len() + 1024 <= CAP);
        let header = decode(&h);
        let event = decode(&event);
        let shown = count.min(32);
        assert_eq!(
            header["permission_denials"].as_array().unwrap().len(),
            shown
        );
        assert_eq!(event["permission_denials"].as_array().unwrap().len(), shown);
        assert_eq!(event["denials_omitted"], count - shown);
        assert_eq!(header["denial_categories"], json!(["unclassified"]));
        if count > shown {
            assert!(
                header["notices"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(format!(
                        "Denial entries omitted: {}.",
                        count - shown
                    )))
            );
        }
    }
    assert!(ResultDenialReport::from_result_line(&result(entries(129)), None).is_err());
}

#[test]
fn near_cap_summary_and_compact_fallback_preserve_notice() {
    let task = task();
    let initial = facts(&task, "");
    let baseline = terminal_projection_with_intent(&initial, None, None).unwrap();
    let title = "x".repeat(CAP - baseline.0.len() - 2);
    let facts = facts(&task, &title);
    let base = terminal_projection_with_intent(&facts, None, None).unwrap();
    assert_eq!(base.0.len(), CAP - 2);
    let r = report(entries(128), Some("2.1.322"));
    let (h, s) = terminal_projection_with_denials(&facts, Some("a summary"), &r).unwrap();
    assert_eq!(h, s);
    assert!(h.len() <= CAP);
    let doc = decode(&h);
    assert_eq!(doc["summary"], Value::Null);
    assert_eq!(doc["permission_denials"], json!([]));
    assert_eq!(doc["denial_categories"], json!(["unclassified"]));
    assert_eq!(doc["note"], "Observer identity and metrics unverified.");
    assert!(
        doc["notices"]
            .as_array()
            .unwrap()
            .contains(&json!("Denial entries omitted: 128."))
    );
}

#[test]
fn summary_is_kept_when_minimum_fits_even_if_first_entry_does_not() {
    let task = task();
    let base = terminal_projection_with_intent(&facts(&task, ""), None, Some("done")).unwrap();
    let title = "x".repeat(CAP - base.0.len() - 100);
    let facts = facts(&task, &title);
    let r = report(
        json!([{"tool_use_id":"界".repeat(200),"tool_name":"🙂".repeat(200)}]),
        None,
    );
    let (header, _) = terminal_projection_with_denials(&facts, Some("done"), &r).unwrap();
    let doc = decode(&header);
    assert!(header.len() <= CAP);
    assert_eq!(doc["summary"], "done");
    assert_eq!(doc["permission_denials"], json!([]));
    assert_eq!(doc["denial_categories"], json!(["unclassified"]));
    assert!(
        doc["notices"]
            .as_array()
            .unwrap()
            .contains(&json!("Denial entries omitted: 1."))
    );
    let event = decode(
        &task_finished_with_denials(&facts, 7, &ExecutionObservation::default(), &r).unwrap(),
    );
    assert_eq!(event["permission_denials"].as_array().unwrap().len(), 1);
    assert_eq!(event["denials_omitted"], 0);
}
