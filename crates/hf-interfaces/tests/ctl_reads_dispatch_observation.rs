#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod ctl_reads_support;

use ctl_reads_support::{Fake, ID, OTHER, args, fake, identity};
use hf_domain::ctl::caller::PidObservation;
use hf_interfaces::ctl::dispatch::dispatch;
use serde_json::Value;

fn document(fake: &Fake, argv: &[&str]) -> Value {
    let out = dispatch(&args(argv), fake);
    assert_eq!(out.code, 0, "{}", out.stderr);
    serde_json::from_str(&out.stdout).unwrap()
}

#[test]
fn detailed_origin_liveness_is_separate_from_task_status_and_attached_relationship() {
    let baseline = fake("running", None, PidObservation::Present(identity(9)));
    let baseline_status = document(&baseline, &["status", ID, "--json"])["task"]["status"].clone();
    let mut source = fake("running", None, PidObservation::Present(identity(9)));
    source.dispatch_origin = Some(identity(9));

    let value = document(&source, &["status", ID, "--json"]);
    let task = &value["task"];
    assert_eq!(task["status"], baseline_status);
    assert_eq!(task["exit_code"], Value::Null);
    assert_eq!(task["dispatch_origin"]["pid"], 9);
    assert_eq!(task["responding_server"]["pid"], 9);
    assert_eq!(task["observation_mode"], "attached");
    assert_eq!(task["recovered"], false);
    assert_eq!(task["supervision"]["dispatch_origin_state"], "alive");
    assert_eq!(&*source.dispatch_calls.borrow(), &[ID.to_owned()]);
    assert_eq!(source.process_views.get(), 1);
}

#[test]
fn absent_origin_stays_unknown_and_does_not_copy_positive_legacy_adoption_fields() {
    let mut source = fake("running", None, PidObservation::Present(identity(9)));
    source.status_extra = r#", "adopted_after_restart":true, "supervision":{"dispatch_origin_state":"alive","kept_detail":"value"}"#;

    let value = document(&source, &["status", ID, "--json"]);
    let task = &value["task"];
    assert_eq!(task["dispatch_origin"], Value::Null);
    assert_eq!(task["observation_mode"], "unknown");
    assert_eq!(task["recovered"], true);
    assert!(task.get("adopted_after_restart").is_none());
    assert!(task["supervision"].get("dispatch_origin_state").is_none());
    assert_eq!(task["supervision"]["kept_detail"], "value");
}

#[test]
fn terminal_origin_state_is_undecidable_unless_it_is_the_exact_responder_generation() {
    let mut other = fake("completed", Some(0), PidObservation::Present(identity(9)));
    other.dispatch_origin = Some(identity(10));
    let value = document(&other, &["status", ID, "--json"]);
    assert_eq!(value["task"]["status"], "completed");
    assert_eq!(
        value["task"]["supervision"]["dispatch_origin_state"],
        "undecidable"
    );

    let mut same = fake("completed", Some(0), PidObservation::Present(identity(9)));
    same.dispatch_origin = Some(identity(9));
    let value = document(&same, &["status", ID, "--json"]);
    assert_eq!(
        value["task"]["supervision"]["dispatch_origin_state"],
        "alive"
    );
}

#[test]
fn observer_parent_changes_relationship_only_and_keeps_actual_responder_identity() {
    let mut source = fake("running", None, PidObservation::Present(identity(9)));
    source.dispatch_origin = Some(identity(9));
    source.parent = Some(identity(77));

    let task = &document(&source, &["status", ID, "--observer-parent", "--json"])["task"];
    assert_eq!(task["observer_kind"], "parent_process");
    assert_eq!(task["observing_process"]["pid"], 77);
    assert_eq!(task["responding_server"]["pid"], 9);
    assert_eq!(task["dispatch_origin"]["pid"], 9);
    assert_eq!(task["observation_mode"], "recovered");
    assert_eq!(task["recovered"], true);
}

#[test]
fn unavailable_parent_is_neutral_without_erasing_the_actual_responder() {
    let mut source = fake("running", None, PidObservation::Present(identity(9)));
    source.dispatch_origin = Some(identity(9));
    source.parent = None;

    let task = &document(&source, &["status", ID, "--observer-parent", "--json"])["task"];
    assert_eq!(task["observer_state"], "undecidable");
    assert_eq!(task["observing_process"], Value::Null);
    assert_eq!(task["responding_server"]["pid"], 9);
    assert_eq!(task["dispatch_origin"]["pid"], 9);
    assert_eq!(task["observation_mode"], "unknown");
    assert_eq!(task["recovered"], true);
}

#[test]
fn batch_shares_one_responder_snapshot_and_catalog_rows_omit_origin_liveness() {
    let mut source = fake("running", None, PidObservation::Present(identity(9)));
    source.dispatch_origin = Some(identity(9));

    let value = document(
        &source,
        &[
            "status-batch",
            "--task-ids",
            &format!("{ID},{OTHER}"),
            "--json",
        ],
    );
    assert_eq!(source.process_views.get(), 1);
    assert_eq!(
        &*source.dispatch_calls.borrow(),
        &[ID.to_owned(), OTHER.to_owned()]
    );
    assert_eq!(value["tasks"].as_array().unwrap().len(), 2);
    for task in value["tasks"].as_array().unwrap() {
        assert_eq!(task["dispatch_origin"]["pid"], 9);
        assert_eq!(task["supervision"]["dispatch_origin_state"], "alive");
    }

    source.dispatch_calls.borrow_mut().clear();
    let page = document(&source, &["task-list-page", "--limit", "1", "--json"]);
    let item = &page["result"]["items"][0];
    assert_eq!(item["dispatch_origin"]["pid"], 9);
    assert_eq!(item["observation_mode"], "attached");
    assert!(item["supervision"].get("dispatch_origin_state").is_none());
    assert_eq!(&*source.dispatch_calls.borrow(), &[ID.to_owned()]);
}

#[test]
fn catalog_header_pruning_keeps_membership_and_cursor_and_falls_back_to_unknown() {
    let mut baseline = fake("running", None, PidObservation::Present(identity(9)));
    let padding = (0..7)
        .map(|index| format!(r#""pad_{index}":"{}""#, "x".repeat(175)))
        .collect::<Vec<_>>()
        .join(", ");
    let padding: &'static str = Box::leak(format!(", {padding}").into_boxed_str());
    baseline.header_extra = padding;
    let base = document(&baseline, &["task-list-page", "--limit", "1", "--json"]);

    let mut qualified = fake("running", None, PidObservation::Present(identity(9)));
    qualified.header_extra = padding;
    qualified.dispatch_origin = Some(identity(9));
    let overlaid = document(&qualified, &["task-list-page", "--limit", "1", "--json"]);

    let base_item = &base["result"]["items"][0];
    let item = &overlaid["result"]["items"][0];
    assert_eq!(item["task_id"], base_item["task_id"], "item: {item}");
    assert_eq!(
        overlaid["result"]["next_cursor"], base["result"]["next_cursor"],
        "item: {item}"
    );
    assert!(
        !base_item["needs_direct_lookup"].as_bool().unwrap_or(false),
        "baseline item: {base_item}"
    );
    assert!(
        base_item.get("pad_0").is_some(),
        "baseline item: {base_item}"
    );
    assert!(
        item.get("dispatch_origin").is_none_or(Value::is_null),
        "pruned origin identity remained in item: {item}"
    );
    assert_eq!(item["observation_mode"], "unknown", "item: {item}");
    assert_eq!(item["recovered"], true, "item: {item}");
    assert!(
        item["supervision"].get("dispatch_origin_state").is_none(),
        "item: {item}"
    );
}
