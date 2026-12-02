#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Builders and the contract checker shared by the survivor reporting tests.
pub mod checker;
pub mod sha256;

use hf_domain::{
    process::ProcessIdentity,
    survivor::{ReportingBinding, ReportingContext, SurvivorAttribution, SurvivorSample},
};
use serde_json::{Value, json};

pub const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";
pub const GENERATION: &str = "0123456789abcdef0123456789abcdef";
pub const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/task-survivor-report-v1"
);

pub fn identity(pid: u32, start: u64, boot: &str) -> ProcessIdentity {
    ProcessIdentity::new(pid, start, 17, boot.into()).unwrap()
}

pub fn root() -> ProcessIdentity {
    identity(200, 300, BOOT)
}

pub fn sample(identity: ProcessIdentity, ppid: u32, zombie: bool, at: u64) -> SurvivorSample {
    SurvivorSample {
        identity,
        ppid,
        zombie,
        at,
    }
}

/// A chain leaf -> middle -> root with observation stamps 10..=12 before and 20..=22 after.
pub fn attribution(root: &ProcessIdentity, leaf_pid: u32) -> SurvivorAttribution {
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

/// The leaf of `attribution`, observed alive and running under launchd at `at`.
pub fn live_leaf(leaf_pid: u32, at: u64) -> SurvivorSample {
    sample(identity(leaf_pid, 100, BOOT), 1, false, at)
}

pub fn context(status: &str, evidence: Option<Vec<u8>>) -> ReportingContext {
    ReportingContext {
        status: status.into(),
        attempt: GENERATION.into(),
        child: root(),
        evidence,
    }
}

pub fn bound(status: &str, evidence: Option<Vec<u8>>) -> ReportingBinding {
    ReportingBinding::Bound(context(status, evidence))
}

pub fn envelope(report: &Value, status: &str) -> Value {
    json!({"status": status, "survivors": report})
}

pub fn cancel_envelope(report: &Value, status: &str) -> Value {
    json!({"cancel_result": {"cascade": {"cascade_incomplete": true},
                             "status": status, "survivors": report}})
}

/// Asserts the report satisfies the vendored contract in both placements and returns its state.
pub fn assert_contract(report: &Value, status: &str) -> String {
    let state = checker::evaluate(&envelope(report, status))
        .unwrap_or_else(|reason| panic!("contract refusal {reason}: {report}"));
    assert_eq!(
        checker::evaluate(&cancel_envelope(report, status)),
        Ok(state.clone())
    );
    state
}

pub fn reasons(report: &Value) -> Vec<String> {
    report["coverage_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_owned())
        .collect()
}

pub fn read_fixture(name: &str) -> Vec<u8> {
    std::fs::read(std::path::Path::new(FIXTURES).join(name)).unwrap()
}

/// The `coverage_reasons` a vendored specimen declares.
pub fn fixture_reasons(name: &str) -> Vec<String> {
    let doc: Value = serde_json::from_slice(&read_fixture(name)).unwrap();
    let doc = &doc["document"];
    let report = doc
        .get("survivors")
        .unwrap_or_else(|| &doc["cancel_result"]["survivors"]);
    reasons(report)
}

fn ident_json(value: &ProcessIdentity) -> Value {
    json!({"pid":value.pid(),"start_seconds":value.start_seconds(),
           "start_microseconds":value.start_microseconds(),"boot_uuid":value.boot_uuid()})
}

fn sample_json(value: &SurvivorSample) -> Value {
    json!({"identity":ident_json(&value.identity),"ppid":value.ppid,
           "zombie":value.zombie,"at":value.at,"sequence":value.at})
}

fn rows_json(items: &[SurvivorAttribution]) -> Vec<Value> {
    items
        .iter()
        .map(|item| {
            let chain: Vec<_> = item
                .before
                .iter()
                .zip(&item.after)
                .map(|(b, a)| json!({"before":sample_json(b),"after":sample_json(a)}))
                .collect();
            json!({"name":item.name,"chain":chain})
        })
        .collect()
}

/// The canonical version 1 encoding written by engines before the containment slice.
pub fn v1_bytes(
    root: &ProcessIdentity,
    generation: &str,
    items: &[SurvivorAttribution],
    truncated: bool,
) -> Vec<u8> {
    serde_json::to_vec(
        &json!({"v":1,"root":ident_json(root),"generation":generation,
        "rows":rows_json(items),"truncated":truncated}),
    )
    .unwrap()
}

/// A canonical version 2 encoding built independently of the production encoder.
pub fn v2_bytes(
    root: &ProcessIdentity,
    generation: &str,
    items: &[SurvivorAttribution],
    reasons: &[&str],
    final_scan: Option<(u64, u64)>,
) -> Vec<u8> {
    let marker = final_scan.map(|(at, sequence)| json!({"at":at,"sequence":sequence}));
    serde_json::to_vec(
        &json!({"v":2,"root":ident_json(root),"generation":generation,
        "rows":rows_json(items),"reasons":reasons,"final_scan":marker}),
    )
    .unwrap()
}

/// A two-node item whose numbers and name are as wide as the encoding allows.
pub fn fat(root: &ProcessIdentity, index: u32, name_len: usize) -> SurvivorAttribution {
    let base = 18_000_000_000_000_000_000u64;
    let leaf = identity(
        2_000_000_000 + index,
        18_000_000_000_000_000_000 + u64::from(index),
        BOOT,
    );
    let at = |offset: u64| base + offset;
    SurvivorAttribution {
        name: "n".repeat(name_len),
        before: vec![
            sample(leaf.clone(), root.pid(), false, at(u64::from(index))),
            sample(root.clone(), 1, false, at(100)),
        ],
        after: vec![
            sample(leaf, root.pid(), false, at(200 + u64::from(index))),
            sample(root.clone(), 1, false, at(300)),
        ],
    }
}

/// A three-node item (leaf, middle, root) with as wide numbers as `fat`.
pub fn fat3(root: &ProcessIdentity, index: u32, name_len: usize) -> SurvivorAttribution {
    let base = 18_000_000_000_000_000_000u64;
    let leaf = identity(
        2_000_000_000 + index,
        18_000_000_000_000_000_000 + u64::from(index),
        BOOT,
    );
    let middle = identity(2_100_000_000 + index, 18_100_000_000_000_000_000, BOOT);
    SurvivorAttribution {
        name: "n".repeat(name_len),
        before: vec![
            sample(leaf.clone(), middle.pid(), false, base + u64::from(index)),
            sample(middle.clone(), root.pid(), false, base + 100),
            sample(root.clone(), 1, false, base + 101),
        ],
        after: vec![
            sample(leaf, middle.pid(), false, base + 200 + u64::from(index)),
            sample(middle, root.pid(), false, base + 201),
            sample(root.clone(), 1, false, base + 300),
        ],
    }
}

/// Version 1 bytes of a full archive: 15 wide two-node items and one three-node item (33
/// nodes), names trimmed until the encoding is within 20 bytes of the 16,000 byte limit.
pub fn full_v1(root: &ProcessIdentity) -> (Vec<u8>, Vec<SurvivorAttribution>) {
    let mut items: Vec<_> = (0..15).map(|i| fat(root, i, 64)).collect();
    items.push(fat3(root, 15, 64));
    loop {
        let bytes = v1_bytes(root, GENERATION, &items, false);
        if bytes.len() <= 16_000 {
            assert!(bytes.len() >= 15_980, "full archive size {}", bytes.len());
            return (bytes, items);
        }
        let longest = items.iter_mut().max_by_key(|item| item.name.len()).unwrap();
        longest.name.pop();
    }
}
