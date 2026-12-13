#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Black-box behaviour of `harflow-setup` for Claude Code, Codex and Antigravity that the replayed
//! corpus does not pin: stdin is closed, a dry run never starts a client, the gate and the interim
//! refusal come before any client runs, and the clients the engine does not serve yet stay refused.
//! Every run is confined to a temporary root; the fake CLIs there only log what they were asked.
mod setup_install_support;
mod setup_status_support;
use setup_install_support::{env, rig, run, script, tree::snapshot};
use std::fs;

/// A client fake that logs its argv, its working directory and whether stdin is already at end of
/// file, then exits 0.
const PROBE: &str = "if read line; then in=data; else in=eof; fi\necho \"$0 $* cwd=$PWD stdin=$in\" >> \"$HF_ARGV_LOG\"";

fn fakes(label: &str) -> setup_status_support::Root {
    let root = rig(label);
    for name in ["claude", "codex", "agy"] {
        script(&root.0.join("bin").join(name), PROBE);
    }
    root
}

fn log(root: &setup_status_support::Root) -> String {
    fs::read_to_string(root.0.join("argv.log")).unwrap_or_default()
}

#[test]
fn clients_run_from_the_home_directory_with_stdin_at_end_of_file() {
    let root = fakes("cli-stdin");
    let home = fs::canonicalize(root.0.join("home")).unwrap();
    let ran = run(&root, &["--client", "claude-code,codex,antigravity"], &[]);
    assert_eq!(ran.exit, 0, "{}", ran.stderr);
    let log = log(&root);
    assert_eq!(log.lines().count(), 3, "{log}");
    for line in log.lines() {
        assert!(
            line.ends_with(&format!("cwd={} stdin=eof", home.display())),
            "{line}"
        );
    }
}

#[test]
fn a_dry_run_starts_no_client_in_either_output_mode_except_the_json_listing() {
    let root = fakes("cli-dry");
    let before = snapshot(&root);
    let human = run(
        &root,
        &["--client", "claude-code,codex,antigravity", "--dry-run"],
        &[],
    );
    assert_eq!(human.exit, 0, "{}", human.stderr);
    assert_eq!(log(&root), "");
    let json = run(
        &root,
        &[
            "--client",
            "claude-code,codex,antigravity",
            "--dry-run",
            "--json",
        ],
        &[],
    );
    assert_eq!(json.exit, 0, "{}", json.stderr);
    let only = log(&root);
    assert!(only.contains("/codex mcp list"), "{only}");
    assert_eq!(only.lines().count(), 1, "{only}");
    assert!(only.contains("mcp list --json"), "{only}");
    assert_eq!(snapshot(&root), before);
}

#[test]
fn the_gate_and_the_interim_refusal_come_before_any_client_runs() {
    let root = fakes("cli-gate");
    let gated = run(&root, &["--client", "codex"], &[("HARFLOW_DEPTH", "x")]);
    assert_eq!(gated.exit, 1);
    assert!(
        gated
            .stderr
            .starts_with("error: HARFLOW_DEPTH is malformed"),
        "{}",
        gated.stderr
    );
    let refused = run(&root, &["--client", "codex,vibe"], &[]);
    assert_eq!(refused.exit, 1);
    assert_eq!(
        refused.stderr,
        "error: install and uninstall are not available in this engine yet\n"
    );
    assert_eq!(log(&root), "");
}

#[test]
fn a_named_client_whose_cli_is_not_on_path_fails_and_is_never_started() {
    let root = rig("cli-absent");
    assert!(env(&root, &[]).iter().any(|(key, _)| key == "PATH"));
    let ran = run(&root, &["--client", "codex"], &[]);
    assert!(ran.stdout.contains("failed"), "{}", ran.stdout);
    assert_eq!(log(&root), "");
}
