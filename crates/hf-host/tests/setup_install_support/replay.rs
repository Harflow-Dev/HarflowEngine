//! The replay of a recorded Python corpus against the built binary, shared by the oracle tests:
//! output, exit code, the fake CLIs' argv log and the resulting file tree on a confined root.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]
use super::{
    differences::{Difference, Expect, Tree},
    platform_spelling, prepare, run_confined, scenario_id,
    tree::{Entry, normalize, recorded, snapshot, to_linux},
    unlock,
};
use crate::setup_status_support::{Root, get, read_json, text};
use hf_domain::workflow::json::Json;
use std::fs;

pub type Outcome = (i32, String, String);

fn recorded_runs(entry: &Json) -> Vec<Outcome> {
    get(entry, "runs")
        .and_then(Json::as_array)
        .unwrap()
        .iter()
        .map(|run| {
            let exit = get(run, "exit")
                .and_then(Json::as_int)
                .and_then(|n| n.to_i64())
                .unwrap();
            (
                i32::try_from(exit).unwrap(),
                platform_spelling(text(run, "stdout").unwrap()),
                platform_spelling(text(run, "stderr").unwrap()),
            )
        })
        .collect()
}

fn adjusted(listed: &[Difference], id: &str, mut runs: Vec<Outcome>) -> Vec<Outcome> {
    let Some(entry) = listed.iter().find(|entry| entry.id == id) else {
        return runs;
    };
    let last = runs.last_mut().unwrap();
    match &entry.expect {
        Expect::Explicit {
            exit,
            stdout,
            stderr,
        } => {
            *last = (*exit, platform_spelling(stdout), platform_spelling(stderr));
        }
        Expect::Spans { exit, pairs } => {
            for (from, to, count) in pairs {
                let (from, to) = (platform_spelling(from), platform_spelling(to));
                let found = last.1.matches(&from).count() + last.2.matches(&from).count();
                assert_eq!(found, *count, "{id}: span count for {from}");
                last.1 = last.1.replace(&from, &to);
                last.2 = last.2.replace(&from, &to);
            }
            last.0 = exit.unwrap_or(last.0);
        }
    }
    runs
}

fn expected_tree(listed: &[Difference], id: &str, list: &Json, before: &[Entry]) -> Vec<Entry> {
    let all = recorded(list, &|text| text.to_owned());
    let all = if cfg!(target_os = "macos") {
        all
    } else {
        to_linux(all)
    };
    match listed
        .iter()
        .find(|entry| entry.id == id)
        .map(|entry| &entry.tree)
    {
        None | Some(Tree::Recorded) => all,
        Some(Tree::Unchanged) => before.to_vec(),
        Some(Tree::Without(prefix)) => all
            .into_iter()
            .filter(|entry| entry.path != *prefix && !entry.path.starts_with(&format!("{prefix}/")))
            .collect(),
    }
}

pub fn replay(listed: &[Difference], scenario: &Json, expected: &Json, failures: &mut Vec<String>) {
    let id = scenario_id(scenario);
    assert_eq!(text(expected, "id"), Some(id));
    let root = Root::new("install-oracle");
    let (runs, env) = prepare(&root, scenario);
    let before = snapshot(&root);
    let actual: Vec<Outcome> = runs
        .iter()
        .map(|argv| {
            let ran = run_confined(&root, argv, &env);
            (
                ran.exit,
                normalize(&ran.stdout, &root),
                normalize(&ran.stderr, &root),
            )
        })
        .collect();
    let log = fs::read_to_string(root.0.join("argv.log")).unwrap_or_default();
    let (log, tree) = (normalize(&log, &root), snapshot(&root));
    unlock(&root.0);
    let want = adjusted(listed, id, recorded_runs(expected));
    let want_log = platform_spelling(text(expected, "argv_log").unwrap());
    let want_tree = expected_tree(listed, id, get(expected, "tree").unwrap(), &before);
    if actual != want || log != want_log || tree != want_tree {
        let diff: Vec<String> = tree
            .iter()
            .filter(|entry| !want_tree.contains(entry))
            .map(|entry| format!("  extra   {entry:?}"))
            .chain(
                want_tree
                    .iter()
                    .filter(|entry| !tree.contains(entry))
                    .map(|entry| format!("  missing {entry:?}")),
            )
            .collect();
        failures.push(format!(
            "{id} {runs:?}\n  expected {want:?}\n  actual   {actual:?}\n  log {log:?} vs {want_log:?}\n{}",
            diff.join("\n")
        ));
    }
}

/// Replays every scenario under `fixture` and asserts none differs beyond `listed`.
pub fn replay_all(fixture: &str, listed: &[Difference]) {
    let scenarios = read_json(&format!("{fixture}/scenarios.json"));
    let expected = read_json(&format!("{fixture}/expected.json"));
    let (scenarios, expected) = (scenarios.as_array().unwrap(), expected.as_array().unwrap());
    assert_eq!(scenarios.len(), expected.len());
    let mut failures = Vec::new();
    for (scenario, recorded) in scenarios.iter().zip(expected) {
        replay(listed, scenario, recorded, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "{} of {} scenarios differ:\n{}",
        failures.len(),
        scenarios.len(),
        failures.join("\n")
    );
}
