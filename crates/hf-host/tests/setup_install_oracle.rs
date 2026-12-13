#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Replays the Python reference runs of `harflow-setup` install, `--dry-run` and `--uninstall`
//! (Claude desktop app and Cursor) against the built binary on confined temporary roots, and
//! compares output, exit code, the fake CLIs' argv log and the resulting file tree. Only the root,
//! the product version, backup stamps and temporary file names are normalized; every other
//! recorded difference is listed in `DIFFERENCES` with the ledger row that owns it.
mod setup_install_support;
mod setup_status_support;
use hf_domain::workflow::json::Json;
use setup_install_support::{
    differences::{Expect, Tree, differences},
    platform_spelling, prepare, run_confined, scenario_id,
    tree::{Entry, linux_spelling, normalize, recorded, snapshot, to_linux},
};
use setup_status_support::{Root, get, read_json, text};
use std::fs;

const FIXTURE: &str = "tests/fixtures/setup_install_oracle";

type Outcome = (i32, String, String);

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

fn adjusted(id: &str, mut runs: Vec<Outcome>) -> Vec<Outcome> {
    let listed = differences();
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

fn expected_tree(id: &str, list: &Json, before: &[Entry]) -> Vec<Entry> {
    let all = recorded(list, &|text| text.to_owned());
    let all = if cfg!(target_os = "macos") {
        all
    } else {
        to_linux(all)
    };
    match differences()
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

fn replay(scenario: &Json, expected: &Json, failures: &mut Vec<String>) {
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
    setup_install_support::unlock(&root.0);
    let want = adjusted(id, recorded_runs(expected));
    let want_log = platform_spelling(text(expected, "argv_log").unwrap());
    let want_tree = expected_tree(id, get(expected, "tree").unwrap(), &before);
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

#[test]
fn recorded_reference_runs_replay() {
    let scenarios = read_json(&format!("{FIXTURE}/scenarios.json"));
    let expected = read_json(&format!("{FIXTURE}/expected.json"));
    let (scenarios, expected) = (scenarios.as_array().unwrap(), expected.as_array().unwrap());
    assert_eq!(scenarios.len(), expected.len());
    let mut failures = Vec::new();
    for (scenario, recorded) in scenarios.iter().zip(expected) {
        replay(scenario, recorded, &mut failures);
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
    for entry in &differences() {
        assert!(
            ids.contains(&entry.id.as_str()),
            "unknown scenario {}",
            entry.id
        );
        assert!(
            entry.row.starts_with("P28B-") || entry.row.starts_with("P28A-"),
            "{}",
            entry.id
        );
        assert!(!entry.reason.is_empty());
    }
}

/// Simulates Linux on any host: the default desktop config location is given explicitly in its
/// Linux spelling, and the macOS-recorded fresh-install outcome, translated, must match the run.
#[test]
fn a_simulated_linux_fresh_install_matches_the_translated_recording() {
    let scenarios = read_json(&format!("{FIXTURE}/scenarios.json"));
    let expected = read_json(&format!("{FIXTURE}/expected.json"));
    let at = scenarios
        .as_array()
        .unwrap()
        .iter()
        .position(|s| scenario_id(s) == "install-desktop-fresh")
        .unwrap();
    let (scenario, recorded_run) = (
        &scenarios.as_array().unwrap()[at],
        &expected.as_array().unwrap()[at],
    );
    let root = Root::new("simulated-linux");
    let (_, env) = prepare(&root, scenario);
    let config = format!(
        "{}/home/.config/Claude/claude_desktop_config.json",
        root.text()
    );
    let argv = [
        "--client",
        "claude-desktop",
        "--desktop-config",
        config.as_str(),
    ]
    .map(str::to_owned);
    let ran = run_confined(&root, &argv, &env);
    let want_tree = to_linux(recorded(get(recorded_run, "tree").unwrap(), &|t| {
        t.to_owned()
    }));
    assert_eq!(snapshot(&root), want_tree);
    let first = &get(recorded_run, "runs").unwrap().as_array().unwrap()[0];
    let want_out = linux_spelling(text(first, "stdout").unwrap());
    assert_eq!(normalize(&ran.stdout, &root), want_out);
}
