#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The reporting projection matrix, every generated report checked against the contract
//! checker and the reasons of the matching vendored specimens.
mod survivor_support;
use hf_domain::{
    process::ProcessIdentity,
    survivor::{ReportingBinding, SurvivorSample},
};
use hf_interfaces::survivor::{
    Coverage, extend_archive, extend_archive_with, project_binding, record_final_scan,
};
use serde_json::{Value, json};
use survivor_support::*;

const NOW: u64 = 100;

fn archive() -> Vec<u8> {
    let root = root();
    extend_archive(None, &root, GENERATION, vec![attribution(&root, 100)]).unwrap()
}

fn marked() -> Vec<u8> {
    record_final_scan(Some(&archive()), &root(), GENERATION, 50).unwrap()
}

fn run(
    binding: &ReportingBinding,
    terminal: bool,
    observed: Option<SurvivorSample>,
    now: Option<u64>,
) -> Option<Value> {
    project_binding(binding, terminal, move |_| observed.clone(), || now)
}

fn alive() -> Option<SurvivorSample> {
    Some(live_leaf(100, 40))
}

fn status(terminal: bool) -> &'static str {
    if terminal { "completed" } else { "running" }
}

/// A report that must exist and satisfy the contract in both placements.
fn valid(
    binding: &ReportingBinding,
    terminal: bool,
    observed: Option<SurvivorSample>,
) -> (Value, String) {
    let report = run(binding, terminal, observed, Some(NOW)).expect("a report");
    let state = assert_contract(&report, status(terminal));
    (report, state)
}

fn pid(value: &Value) -> u64 {
    value["pid"].as_u64().unwrap()
}

#[test]
fn absent_binding_omits_the_report() {
    for terminal in [false, true] {
        assert_eq!(
            run(&ReportingBinding::Absent, terminal, alive(), Some(NOW)),
            None
        );
    }
}

#[test]
fn damaged_binding_reports_binding_unavailable_with_no_invented_identity() {
    for terminal in [false, true] {
        let (report, state) = valid(&ReportingBinding::Damaged, terminal, alive());
        assert_eq!(state, "unknown");
        assert_eq!(report["root"], Value::Null);
        assert_eq!(report["generation"], Value::Null);
        assert_eq!(reasons(&report), ["binding_unavailable"]);
        assert_eq!(report["items"], json!([]));
        assert_eq!(report["nodes"], json!([]));
        assert_eq!(report["inventory"], "unknown");
        assert_eq!(report["truncated"], false);
        assert_eq!(report["final_scan"], Value::Null);
        assert_eq!(
            (&report["at"], &report["sequence"]),
            (&json!(NOW), &json!(NOW))
        );
    }
    assert_eq!(
        fixture_reasons("new-binding-unavailable.json"),
        ["binding_unavailable"]
    );
}

#[test]
fn bound_without_evidence_is_unknown_when_terminal_and_omitted_when_running() {
    let binding = bound("completed", None);
    let (report, state) = valid(&binding, true, alive());
    assert_eq!(state, "unknown");
    assert_eq!(
        reasons(&report),
        [
            "final_scan_not_recorded",
            "root_exited_unattributable",
            "sampling_interval"
        ]
    );
    assert_eq!(pid(&report["root"]), 200);
    assert_eq!(report["generation"], GENERATION);
    assert_eq!(report["items"], json!([]));
    assert_eq!(report["inventory"], "unknown");
    assert_eq!(
        reasons(&report),
        fixture_reasons("new-terminal-final-scan-not-recorded.json")
    );
    assert_eq!(
        run(&bound("running", None), false, alive(), Some(NOW)),
        None
    );
}

#[test]
fn bound_with_unusable_evidence_reports_evidence_unavailable() {
    let other_root = identity(201, 300, BOOT);
    let foreign = extend_archive(None, &other_root, GENERATION, vec![]).unwrap();
    let other_generation = extend_archive(None, &root(), &"f".repeat(32), vec![]).unwrap();
    let unusable = [Vec::new(), b"garbage".to_vec(), foreign, other_generation];
    for evidence in unusable {
        let binding = bound("running", Some(evidence));
        let (report, state) = valid(&binding, false, alive());
        assert_eq!(state, "unknown");
        assert_eq!(reasons(&report), ["evidence_unavailable"]);
        assert_eq!(report["items"], json!([]));
        assert_eq!(report["inventory"], "unknown");
        assert_eq!(report["final_scan"], Value::Null);
        assert_eq!(report["generation"], GENERATION);
        assert_eq!(pid(&report["root"]), 200);
        let terminal = bound("completed", Some(vec![0]));
        let (report, _) = valid(&terminal, true, alive());
        assert_eq!(
            reasons(&report),
            ["evidence_unavailable", "root_exited_unattributable"]
        );
    }
    assert_eq!(
        fixture_reasons("new-evidence-unavailable-zero-item.json"),
        ["evidence_unavailable"]
    );
    assert_eq!(
        fixture_reasons("new-evidence-unavailable-terminal.json"),
        ["evidence_unavailable", "root_exited_unattributable"]
    );
}

#[test]
fn usable_running_evidence_reports_the_alive_item() {
    let binding = bound("running", Some(archive()));
    let (report, state) = valid(&binding, false, alive());
    assert_eq!(state, "present");
    assert_eq!(report["state"], "present");
    assert_eq!(reasons(&report), ["sampling_interval"]);
    assert_eq!(report["inventory"], "partial");
    assert_eq!(report["truncated"], false);
    assert_eq!(report["final_scan"], Value::Null);
    assert_eq!(report["nodes"].as_array().unwrap().len(), 3);
    let item = &report["items"][0];
    assert_eq!(item["state"], "alive");
    assert_eq!(item["basis"], "sampled_ancestry");
    assert_eq!(item["chain"], json!([0, 1, 2]));
    assert_eq!(item["refresh"]["freshness"], "current");
    assert_eq!(item["refresh"]["sequence"], NOW);
    assert_eq!(
        reasons(&report),
        fixture_reasons("new-cancel-survivors-present.json")
    );
}

#[test]
fn running_report_with_the_marker_says_the_root_exited_without_unrecorded() {
    let binding = bound("running", Some(marked()));
    let (report, state) = valid(&binding, false, alive());
    assert_eq!(state, "present");
    assert_eq!(
        reasons(&report),
        ["root_exited_unattributable", "sampling_interval"]
    );
    assert_eq!(report["final_scan"], json!({"at": 50, "sequence": 50}));
    assert!(!reasons(&report).contains(&"final_scan_not_recorded".to_owned()));
    assert_eq!(
        reasons(&report),
        fixture_reasons("new-running-exited-terminal-pending.json")
    );
}

#[test]
fn terminal_report_keeps_and_refreshes_items_without_a_marker() {
    let binding = bound("completed", Some(archive()));
    let (report, state) = valid(&binding, true, alive());
    assert_eq!(state, "present");
    assert_eq!(report["items"][0]["state"], "alive");
    assert_eq!(
        reasons(&report),
        [
            "final_scan_not_recorded",
            "root_exited_unattributable",
            "sampling_interval"
        ]
    );
    assert_eq!(report["final_scan"], Value::Null);
    // The refresh is current: a gone process is reported as such, not as the old sample.
    let (gone, state) = valid(&binding, true, None);
    assert_eq!(state, "unknown");
    assert_eq!(gone["items"][0]["state"], "unknown");
    assert_eq!(
        reasons(&report),
        fixture_reasons("new-terminal-final-scan-not-recorded.json")
    );
}

#[test]
fn terminal_report_with_the_marker_does_not_add_unrecorded() {
    let binding = bound("completed", Some(marked()));
    let (report, _) = valid(&binding, true, alive());
    assert_eq!(
        reasons(&report),
        ["root_exited_unattributable", "sampling_interval"]
    );
    assert_eq!(report["final_scan"], json!({"at": 50, "sequence": 50}));
    assert_eq!(
        reasons(&report),
        fixture_reasons("new-terminal-with-final-scan.json")
    );
}

#[test]
fn stored_collection_limits_appear_as_reasons_and_truncation() {
    let root = root();
    for (truncated, incomplete) in [(true, false), (false, true), (true, true)] {
        let bytes = extend_archive_with(
            None,
            &root,
            GENERATION,
            vec![attribution(&root, 100)],
            Coverage {
                truncated,
                incomplete,
            },
        )
        .unwrap();
        let (report, _) = valid(&bound("running", Some(bytes)), false, alive());
        let mut expected = vec!["sampling_interval"];
        if incomplete {
            expected.insert(0, "collection_incomplete");
        }
        if truncated {
            expected.insert(usize::from(incomplete), "collection_truncated");
        }
        assert_eq!(reasons(&report), expected);
        assert_eq!(report["truncated"], truncated);
        assert_eq!(report["inventory"], "partial");
    }
}

#[test]
fn inventory_is_unknown_for_an_empty_untruncated_scan_and_partial_when_truncated() {
    let root = root();
    let empty = marked_empty(&root, Coverage::default());
    let (report, state) = valid(&bound("running", Some(empty)), false, None);
    assert_eq!(state, "unknown");
    assert_eq!(report["inventory"], "unknown");
    assert_eq!(report["items"], json!([]));
    let truncated = marked_empty(
        &root,
        Coverage {
            truncated: true,
            incomplete: false,
        },
    );
    let (report, _) = valid(&bound("running", Some(truncated)), false, None);
    assert_eq!(report["inventory"], "partial");
    assert_eq!(report["truncated"], true);
}

fn marked_empty(root: &ProcessIdentity, coverage: Coverage) -> Vec<u8> {
    let scan = extend_archive_with(None, root, GENERATION, vec![], coverage);
    record_final_scan(scan.as_deref(), root, GENERATION, 50).unwrap()
}

#[test]
fn lost_refresh_adds_refresh_incomplete_and_leaves_the_item_unknown() {
    let (report, state) = valid(&bound("running", Some(archive())), false, None);
    assert_eq!(state, "unknown");
    assert_eq!(
        reasons(&report),
        ["refresh_incomplete", "sampling_interval"]
    );
    let refresh = &report["items"][0]["refresh"];
    assert_eq!(refresh["result"], "inaccessible");
    assert_eq!(refresh["observation"], Value::Null);
    assert_eq!(report["items"][0]["state"], "unknown");
}

#[test]
fn only_a_live_matching_item_makes_the_report_present() {
    let binding = bound("running", Some(archive()));
    let reused = sample(identity(100, 101, BOOT), 1, false, 40);
    let zombie = sample(identity(100, 100, BOOT), 1, true, 40);
    let stale = sample(identity(100, 100, BOOT), 1, false, 21);
    let future = sample(identity(100, 100, BOOT), 1, false, NOW + 1);
    for (observed, item, state, refresh) in [
        (reused, "unknown", "unknown", false),
        (zombie, "dead", "unknown", false),
        (stale, "unknown", "unknown", true),
        (future, "unknown", "unknown", true),
    ] {
        let (report, found) = valid(&binding, false, Some(observed));
        assert_eq!(report["items"][0]["state"], item);
        assert_eq!(found, state);
        assert_eq!(
            reasons(&report).contains(&"refresh_incomplete".to_owned()),
            refresh
        );
    }
}

#[test]
fn live_items_are_listed_first_and_each_has_its_own_chain() {
    let root = root();
    let bytes = extend_archive(
        None,
        &root,
        GENERATION,
        vec![attribution(&root, 100), attribution(&root, 101)],
    )
    .unwrap();
    let binding = bound("running", Some(bytes));
    let only_second = |pid: u32| (pid == 101).then(|| live_leaf(101, 40));
    let report = project_binding(&binding, false, only_second, || Some(NOW)).unwrap();
    assert_eq!(assert_contract(&report, "running"), "present");
    let states: Vec<_> = report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (pid(&i["identity"]), i["state"].as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(
        states,
        [(101, "alive".to_owned()), (100, "unknown".to_owned())]
    );
    assert_eq!(report["items"][0]["chain"], json!([0, 1, 2]));
    assert_eq!(report["items"][1]["chain"], json!([3, 4, 5]));
    for item in report["items"].as_array().unwrap() {
        assert_eq!(item["basis"], "sampled_ancestry");
    }
}
