#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Replays the Python reference runs of `harflow-ctl mcp-allowlist` (reads, usage and error
//! envelopes, help and the edit gates) against the built binary on temporary roots. Only the
//! scenario root (`<ROOT>`), the value of `product_version` and the order of JSON members
//! (parity row P28D-2) are normalized. Every other recorded difference is listed in
//! `DIFFERENCES` with the parity ledger row that owns it.
mod mcp_allowlist_support;
use mcp_allowlist_support::{
    Root,
    differences::{Difference, Expect, differences},
    get, materialize, normalize,
    order::sorted_lines,
    read_json, run_ctl, text,
};

const FIXTURE: &str = "tests/fixtures/mcp_allowlist_oracle";

type Outcome = (i32, String, String);

fn recorded_outcome(entry: &hf_domain::workflow::json::Json) -> Outcome {
    let exit = get(entry, "exit")
        .and_then(hf_domain::workflow::json::Json::as_int)
        .and_then(|n| n.to_i64())
        .unwrap();
    (
        i32::try_from(exit).unwrap(),
        sorted_lines(text(entry, "stdout").unwrap()),
        text(entry, "stderr").unwrap().to_owned(),
    )
}

fn expected_for(id: &str, recorded: Outcome, listed: &[Difference]) -> Outcome {
    match listed
        .iter()
        .find(|entry| entry.id == id)
        .map(|e| &e.expect)
    {
        None => recorded,
        Some(Expect::Explicit {
            exit,
            stdout,
            stderr,
        }) => (*exit, sorted_lines(stdout), stderr.clone()),
        Some(Expect::Spans { exit, pairs }) => {
            for (from, _) in pairs {
                let found = recorded.1.matches(from.as_str()).count()
                    + recorded.2.matches(from.as_str()).count();
                assert!(found >= 1, "{id}: the span does not occur: {from}");
            }
            let apply = |text: String| {
                pairs
                    .iter()
                    .fold(text, |acc, (from, to)| acc.replace(from.as_str(), to))
            };
            (
                exit.unwrap_or(recorded.0),
                apply(recorded.1),
                apply(recorded.2),
            )
        }
    }
}

#[test]
fn recorded_reference_runs_replay() {
    let scenarios = read_json(&format!("{FIXTURE}/scenarios.json"));
    let expected = read_json(&format!("{FIXTURE}/expected.json"));
    let (scenarios, expected) = (scenarios.as_array().unwrap(), expected.as_array().unwrap());
    assert_eq!(scenarios.len(), expected.len());
    let ids: Vec<&str> = expected.iter().filter_map(|e| text(e, "id")).collect();
    let listed = differences(&ids);
    let mut failures = Vec::new();
    for (scenario, recorded) in scenarios.iter().zip(expected) {
        let id = text(scenario, "id").unwrap();
        assert_eq!(text(recorded, "id"), Some(id));
        let root = Root::new("mcp-oracle");
        let (argv, env) = materialize(&root, scenario);
        let ran = run_ctl(&root, &argv, &env);
        let actual = (
            ran.exit,
            normalize(&ran.stdout, &root),
            normalize(&ran.stderr, &root),
        );
        let plain = recorded_outcome(recorded);
        let want = expected_for(id, plain.clone(), &listed);
        if listed.iter().any(|entry| entry.id == id) && want == plain {
            failures.push(format!(
                "{id}: the listed difference changes nothing in the recording"
            ));
        }
        if actual != want {
            failures.push(format!(
                "{id} {argv:?}\n  expected {want:?}\n  recorded {plain:?}\n  actual   {actual:?}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} scenarios differ:\n{}",
        failures.len(),
        scenarios.len(),
        failures.join("\n")
    );
}

#[test]
fn every_listed_difference_names_a_recorded_scenario_and_a_ledger_row() {
    let expected = read_json(&format!("{FIXTURE}/expected.json"));
    let ids: Vec<&str> = expected
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| text(entry, "id"))
        .collect();
    for entry in &differences(&ids) {
        assert!(
            ids.contains(&entry.id.as_str()),
            "unknown scenario {}",
            entry.id
        );
        assert!(entry.row.starts_with("P28D-"), "{}", entry.id);
        assert!(!entry.reason.is_empty());
    }
}
