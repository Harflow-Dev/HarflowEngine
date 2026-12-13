#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Replays the Python reference runs of `harflow-setup` install, `--dry-run` and `--uninstall`
//! (Claude desktop app and Cursor) against the built binary on confined temporary roots, and
//! compares output, exit code, the fake CLIs' argv log and the resulting file tree. Only the root,
//! the product version, backup stamps and temporary file names are normalized; every other
//! recorded difference is listed in `DIFFERENCES` with the ledger row that owns it.
mod setup_install_support;
mod setup_status_support;
use setup_install_support::{
    differences::differences,
    prepare,
    replay::replay_all,
    run_confined, scenario_id,
    tree::{linux_spelling, normalize, recorded, snapshot, to_linux},
};
use setup_status_support::{Root, get, read_json, text};

const FIXTURE: &str = "tests/fixtures/setup_install_oracle";

#[test]
fn recorded_reference_runs_replay() {
    replay_all(FIXTURE, &differences());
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
