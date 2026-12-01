#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use hf_domain::{
    process::ProcessIdentity,
    survivor::{SurvivorAttribution, SurvivorSample},
};
use hf_interfaces::survivor::{ARCHIVE_LIMIT, archive_matches, extend_archive, project};
use serde_json::Value;

const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";
const GENERATION: &str = "0123456789abcdef0123456789abcdef";

fn identity(pid: u32, start: u64, boot: &str) -> ProcessIdentity {
    ProcessIdentity::new(pid, start, 17, boot.into()).unwrap()
}

fn sample(identity: ProcessIdentity, ppid: u32, zombie: bool, at: u64) -> SurvivorSample {
    SurvivorSample {
        identity,
        ppid,
        zombie,
        at,
    }
}

fn attribution(root: &ProcessIdentity, leaf_pid: u32) -> SurvivorAttribution {
    let leaf = identity(leaf_pid, 100, BOOT);
    let middle = identity(300, 200, BOOT);
    SurvivorAttribution {
        name: "escaped child".into(),
        before: vec![
            sample(leaf.clone(), middle.pid(), false, 10),
            sample(middle.clone(), root.pid(), false, 11),
            sample(root.clone(), 1, false, 12),
        ],
        after: vec![
            sample(leaf, middle.pid(), false, 20),
            sample(middle, root.pid(), false, 21),
            sample(root.clone(), 1, false, 22),
        ],
    }
}

fn archived() -> (ProcessIdentity, Vec<u8>) {
    let root = identity(200, 300, BOOT);
    let bytes = extend_archive(None, &root, GENERATION, vec![attribution(&root, 100)]).unwrap();
    (root, bytes)
}

fn project_report(
    bytes: &[u8],
    observed: Option<SurvivorSample>,
    now: Option<u64>,
) -> Option<Value> {
    project(bytes, move |_| observed.clone(), || now)
}

#[test]
fn escaped_live_process_is_still_reported_present_and_refresh_is_current() {
    let (root, bytes) = archived();
    assert!(archive_matches(&bytes, &root, GENERATION));
    let fresh = sample(identity(100, 100, BOOT), 777, false, 30);
    let report = project_report(&bytes, Some(fresh), Some(40)).unwrap();
    assert_eq!(report["state"], "present");
    assert_eq!(report["items"][0]["state"], "alive");
    assert_eq!(report["items"][0]["refresh"]["freshness"], "current");
    assert_eq!(report["items"][0]["refresh"]["observation"]["ppid"], 777);
    assert_eq!(report["nodes"][0]["before"]["identity"]["pid"], 100);
}

#[test]
fn pid_reuse_zombie_and_lost_observation_have_distinct_conservative_results() {
    let (_, bytes) = archived();

    let reused = sample(identity(100, 101, BOOT), 200, false, 30);
    let report = project_report(&bytes, Some(reused), Some(40)).unwrap();
    assert_eq!(report["items"][0]["state"], "unknown");
    assert_eq!(report["items"][0]["refresh"]["result"], "observed");

    let zombie = sample(identity(100, 100, BOOT), 200, true, 30);
    let report = project_report(&bytes, Some(zombie), Some(40)).unwrap();
    assert_eq!(report["items"][0]["state"], "dead");
    assert_eq!(report["state"], "unknown");

    let report = project_report(&bytes, None, Some(40)).unwrap();
    assert_eq!(report["items"][0]["state"], "unknown");
    assert_eq!(report["items"][0]["refresh"]["observation"], Value::Null);
}

#[test]
fn invalid_boot_and_unstable_intermediate_evidence_are_not_archived() {
    let root = identity(200, 300, BOOT);
    let mut wrong_boot = attribution(&root, 100);
    wrong_boot.before[1].identity = identity(300, 200, "12345678-1234-5678-1234-567812345678");
    let bytes = extend_archive(None, &root, GENERATION, vec![wrong_boot]).unwrap();
    let report = project_report(&bytes, None, Some(40)).unwrap();
    assert_eq!(report["items"].as_array().unwrap().len(), 0);

    let mut unstable = attribution(&root, 100);
    unstable.after[1].ppid = 999;
    let bytes = extend_archive(None, &root, GENERATION, vec![unstable]).unwrap();
    let report = project_report(&bytes, None, Some(40)).unwrap();
    assert_eq!(report["items"].as_array().unwrap().len(), 0);
}

#[test]
fn archive_extension_is_idempotent_and_rejects_wrong_generation_or_oversize_input() {
    let (root, bytes) = archived();
    assert!(extend_archive(Some(&bytes), &root, GENERATION, vec![]).is_none());
    assert!(extend_archive(Some(&bytes), &root, "f".repeat(32).as_str(), vec![]).is_none());
    assert!(extend_archive(None, &root, GENERATION, vec![]).is_some());
    assert!(
        extend_archive(
            Some(&vec![b' '; ARCHIVE_LIMIT + 1]),
            &root,
            GENERATION,
            vec![]
        )
        .is_none()
    );
    assert!(!archive_matches(&bytes, &root, "f".repeat(32).as_str()));
}

#[test]
fn projection_rejects_unstable_clock_or_observations_outside_the_window() {
    let (_, bytes) = archived();
    assert!(project_report(&bytes, None, None).is_none());
    assert!(project_report(&bytes, None, Some(0)).is_none());
    assert!(project_report(&bytes, None, Some(21)).is_none());

    let future = sample(identity(100, 100, BOOT), 200, false, 41);
    assert_eq!(
        project_report(&bytes, Some(future), Some(40)).unwrap()["items"][0]["state"],
        "unknown"
    );
}
