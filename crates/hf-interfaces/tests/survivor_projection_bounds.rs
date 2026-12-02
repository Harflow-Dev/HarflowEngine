#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Projection boundaries: the clock, the report size and the marker's clamping, with every
//! generated report checked against the contract checker.
mod survivor_support;
use hf_domain::survivor::{ReportingBinding, SurvivorSample};
use hf_interfaces::survivor::{extend_archive, project, project_binding, record_final_scan};
use serde_json::{Value, json};
use std::cell::RefCell;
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

fn valid(
    binding: &ReportingBinding,
    terminal: bool,
    observed: Option<SurvivorSample>,
) -> (Value, String) {
    let report = run(binding, terminal, observed, Some(NOW)).expect("a report");
    let state = assert_contract(&report, status(terminal));
    (report, state)
}

#[test]
fn clock_is_read_after_every_observation() {
    let root = root();
    let bytes = extend_archive(
        None,
        &root,
        GENERATION,
        vec![attribution(&root, 100), attribution(&root, 101)],
    )
    .unwrap();
    let log = RefCell::new(Vec::new());
    let report = project_binding(
        &bound("running", Some(bytes)),
        false,
        |pid| {
            log.borrow_mut().push(format!("observe {pid}"));
            Some(live_leaf(pid, 40))
        },
        || {
            log.borrow_mut().push("clock".to_owned());
            Some(NOW)
        },
    );
    assert!(report.is_some());
    let log = log.into_inner();
    assert_eq!(log.last().map(String::as_str), Some("clock"));
    assert_eq!(log.iter().filter(|l| *l == "clock").count(), 1);
    assert_eq!(log.len(), 3, "{log:?}");
}

#[test]
fn without_a_usable_clock_no_report_exists() {
    for now in [None, Some(0)] {
        for binding in [
            ReportingBinding::Damaged,
            bound("completed", None),
            bound("running", Some(archive())),
            bound("running", Some(vec![1])),
        ] {
            assert_eq!(run(&binding, true, alive(), now), None, "{now:?}");
        }
    }
    assert_eq!(project(&archive(), |_| alive(), || None), None);
}

#[test]
fn boundary_before_a_recorded_observation_is_evidence_unavailable() {
    // The newest recorded stamp is 22.
    let binding = bound("running", Some(archive()));
    let report = run(&binding, false, alive(), Some(21)).unwrap();
    assert_eq!(reasons(&report), ["evidence_unavailable"]);
    assert_eq!(report["items"], json!([]));
    assert_eq!(report["at"], 21);
    let report = run(
        &bound("completed", Some(archive())),
        true,
        alive(),
        Some(21),
    )
    .unwrap();
    assert_eq!(
        reasons(&report),
        ["evidence_unavailable", "root_exited_unattributable"]
    );
    assert_eq!(project(&archive(), |_| alive(), || Some(21)), None);
    let at_boundary = run(&binding, false, alive(), Some(22)).unwrap();
    assert!(reasons(&at_boundary).contains(&"sampling_interval".to_owned()));
}

#[test]
fn clock_behind_the_marker_is_evidence_unavailable() {
    let late = record_final_scan(Some(&archive()), &root(), GENERATION, 1000).unwrap();
    let binding = bound("running", Some(late.clone()));
    let report = run(&binding, false, alive(), Some(100)).unwrap();
    assert_eq!(reasons(&report), ["evidence_unavailable"]);
    assert_eq!(report["items"], json!([]));
    assert_eq!(report["final_scan"], json!(null));
    let report = run(&binding, true, alive(), Some(100)).unwrap();
    assert_eq!(
        reasons(&report),
        ["evidence_unavailable", "root_exited_unattributable"]
    );
    let report = run(&binding, false, alive(), Some(500)).unwrap();
    assert_eq!(reasons(&report), ["evidence_unavailable"]);
    let report = run(&binding, false, alive(), Some(1000)).unwrap();
    assert_eq!(report["final_scan"], json!({"at": 1000, "sequence": 1000}));
    assert_eq!(assert_contract(&report, "running"), "present");
    // The marker must not collapse onto an observation: sequence 23 at boundary 22.
    let tight = record_final_scan(Some(&archive()), &root(), GENERATION, 5).unwrap();
    let binding = bound("running", Some(tight));
    let report = run(&binding, false, alive(), Some(22)).unwrap();
    assert_eq!(reasons(&report), ["evidence_unavailable"]);
    assert_eq!(
        project(&binding_bytes(&binding), |_| alive(), || Some(22)),
        None
    );
    let report = run(&binding, false, alive(), Some(23)).unwrap();
    assert_eq!(report["final_scan"], json!({"at": 22, "sequence": 23}));
    assert_contract(&report, "running");
}

fn binding_bytes(binding: &ReportingBinding) -> Vec<u8> {
    match binding {
        ReportingBinding::Bound(context) => context.evidence.clone().unwrap(),
        _ => panic!("not bound"),
    }
}

#[test]
fn zero_item_archive_with_only_the_marker_reports_unknown_exit() {
    let bytes = record_final_scan(None, &root(), GENERATION, 50).unwrap();
    let (report, state) = valid(&bound("running", Some(bytes)), false, None);
    assert_eq!(state, "unknown");
    assert_eq!(
        reasons(&report),
        ["root_exited_unattributable", "sampling_interval"]
    );
    assert_eq!(report["items"], json!([]));
    assert_eq!(report["inventory"], "unknown");
    assert_eq!(report["final_scan"], json!({"at": 50, "sequence": 50}));
}

#[test]
fn public_projection_of_a_stored_archive_matches_the_running_binding() {
    let direct = project(&archive(), |_| alive(), || Some(NOW)).unwrap();
    let (through_binding, _) = valid(&bound("running", Some(archive())), false, alive());
    assert_eq!(direct, through_binding);
    assert_eq!(project(b"garbage", |_| alive(), || Some(NOW)), None);
}

#[test]
fn oversized_reports_trim_items_and_say_they_are_truncated() {
    let root = root();
    let mut bytes: Option<Vec<u8>> = None;
    for index in 0..16 {
        let fresh = vec![fat(&root, index, 64)];
        bytes = extend_archive(bytes.as_deref(), &root, GENERATION, fresh).or(bytes);
    }
    let bytes = bytes.unwrap();
    let stored = serde_json::from_slice::<Value>(&bytes).unwrap()["rows"]
        .as_array()
        .unwrap()
        .len();
    let now = 18_000_000_000_000_001_000u64;
    let binding = bound("running", Some(bytes));
    let observe = |pid: u32| {
        Some(sample(
            identity(
                pid,
                18_000_000_000_000_000_000 + u64::from(pid - 2_000_000_000),
                BOOT,
            ),
            1,
            false,
            now - 10,
        ))
    };
    let report = project_binding(&binding, false, observe, || Some(now)).unwrap();
    assert_eq!(assert_contract(&report, "running"), "present");
    let kept = report["items"].as_array().unwrap().len();
    assert!(serde_json::to_vec(&report).unwrap().len() <= 24_000);
    assert!(
        kept < stored,
        "report of {kept} items did not need trimming"
    );
    assert_eq!(report["truncated"], true);
    assert_eq!(report["inventory"], "partial");
    assert!(reasons(&report).contains(&"collection_truncated".to_owned()));
    assert_eq!(report["nodes"].as_array().unwrap().len(), kept * 2);
}

#[test]
fn every_generated_reason_list_is_sorted_and_unique() {
    let cases: Vec<(ReportingBinding, bool)> = vec![
        (ReportingBinding::Damaged, true),
        (bound("completed", None), true),
        (bound("running", Some(vec![0])), false),
        (bound("completed", Some(vec![0])), true),
        (bound("running", Some(archive())), false),
        (bound("running", Some(marked())), false),
        (bound("completed", Some(archive())), true),
        (bound("completed", Some(marked())), true),
    ];
    for (binding, terminal) in cases {
        for observed in [alive(), None] {
            let report = run(&binding, terminal, observed, Some(NOW)).unwrap();
            let listed = reasons(&report);
            let mut sorted = listed.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(listed, sorted);
            assert!(!listed.is_empty());
            assert_contract(&report, status(terminal));
        }
    }
}
