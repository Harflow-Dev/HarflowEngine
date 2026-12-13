#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Replays the Python reference runs of `harflow-setup` install, `--dry-run` and `--uninstall` for
//! Claude Code, Codex and Antigravity against the built binary on confined temporary roots. The
//! fake CLIs there reply from scripted sequences and only log their argv and working directory.
//! Output, exit code, that log and the resulting file tree are compared; only the root, the product
//! version, backup stamps and temporary file names are normalized, and every other recorded
//! difference is listed in `cli_differences` with the ledger row that owns it.
mod setup_install_support;
mod setup_status_support;
use setup_install_support::{cli_differences::differences, replay::replay_all};
use setup_status_support::{read_json, text};

const FIXTURE: &str = "tests/fixtures/setup_cli_oracle";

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
            ["P28C1-", "P28A-", "P28B-"]
                .iter()
                .any(|prefix| entry.row.starts_with(prefix)),
            "{}",
            entry.id
        );
        assert!(!entry.reason.is_empty());
    }
}
