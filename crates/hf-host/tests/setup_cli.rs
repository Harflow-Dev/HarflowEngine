#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Black-box behaviour of `harflow-setup` for the five CLI clients that the replayed
//! corpus does not pin: stdin is closed, a dry run never starts a client and the gate comes before any
//! client runs.
//! Every run is confined to a temporary root; the fake CLIs there only log what they were asked.
mod setup_install_support;
mod setup_status_support;
use setup_install_support::{env, rig, run, script, tree::snapshot};
use std::fs;

/// A client fake that logs its argv, its working directory and whether stdin is already at end of
/// file, then exits 0.
const ALL_FIVE: &str = "claude-code,codex,opencode,vibe,antigravity";

const PROBE: &str = "if read line; then in=data; else in=eof; fi\necho \"$0 $* cwd=$PWD stdin=$in\" >> \"$HF_ARGV_LOG\"";

fn fakes(label: &str) -> setup_status_support::Root {
    let root = rig(label);
    for name in ["claude", "codex", "agy", "opencode"] {
        script(&root.0.join("bin").join(name), PROBE);
    }
    let said = format!("{PROBE}\necho 'Added MCP server `harflow`.'");
    script(&root.0.join("bin/vibe"), &said);
    root
}

fn log(root: &setup_status_support::Root) -> String {
    fs::read_to_string(root.0.join("argv.log")).unwrap_or_default()
}

#[test]
fn clients_run_from_the_home_directory_with_stdin_at_end_of_file() {
    let root = fakes("cli-stdin");
    let home = fs::canonicalize(root.0.join("home")).unwrap();
    let ran = run(&root, &["--client", ALL_FIVE], &[]);
    assert_eq!(ran.exit, 0, "{}", ran.stderr);
    let log = log(&root);
    assert_eq!(log.lines().count(), 5, "{log}");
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
    let human = run(&root, &["--client", ALL_FIVE, "--dry-run"], &[]);
    assert_eq!(human.exit, 0, "{}", human.stderr);
    assert_eq!(log(&root), "");
    let json = run(&root, &["--client", ALL_FIVE, "--dry-run", "--json"], &[]);
    assert_eq!(json.exit, 0, "{}", json.stderr);
    let only = log(&root);
    assert!(only.contains("/codex mcp list"), "{only}");
    assert_eq!(only.lines().count(), 1, "{only}");
    assert!(only.contains("mcp list --json"), "{only}");
    assert_eq!(snapshot(&root), before);
}

#[test]
fn the_gate_comes_before_any_client_runs() {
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
    let vibe = run(
        &root,
        &["--client", "codex,vibe"],
        &[("HARFLOW_DEPTH", "x")],
    );
    assert_eq!(vibe.exit, 1);
    assert!(
        vibe.stderr.starts_with("error: HARFLOW_DEPTH is malformed"),
        "{}",
        vibe.stderr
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

#[test]
fn an_uninstall_backs_up_vibes_config_before_vibe_runs_and_never_starts_opencode() {
    let root = fakes("cli-vibe-backup");
    script(
        &root.0.join("bin/vibe"),
        "b=no\nfor f in \"$HOME\"/.vibe/config.toml.bak-*; do [ -e \"$f\" ] && b=yes; done\necho \"vibe $* backup=$b\" >> \"$HF_ARGV_LOG\"\necho 'Removed MCP server `harflow`.'",
    );
    script(
        &root.0.join("bin/opencode"),
        "echo \"opencode $*\" >> \"$HF_ARGV_LOG\"",
    );
    let config = root.0.join("home/.vibe/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "# keep me\n").unwrap();
    let entry = root.0.join("home/.config/opencode/opencode.jsonc");
    fs::create_dir_all(entry.parent().unwrap()).unwrap();
    fs::write(&entry, "{\"mcp\": {\"harflow\": {}}}").unwrap();
    let ran = run(&root, &["--client", "vibe,opencode", "--uninstall"], &[]);
    assert_eq!(ran.exit, 0, "{}{}", ran.stdout, ran.stderr);
    assert_eq!(log(&root), "vibe mcp remove harflow backup=yes\n");
    assert!(
        ran.stdout
            .contains("first (vibe mcp remove strips comments)")
    );
    assert!(ran.stdout.contains("skipped"), "{}", ran.stdout);
    let backups: Vec<_> = fs::read_dir(config.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().contains("config.toml.bak-"))
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(&backups[0]).unwrap(), "# keep me\n");
}

#[test]
fn an_install_replacement_of_vibes_entry_makes_no_backup() {
    let root = fakes("cli-vibe-replace");
    let counter = root.0.join("vibe.n");
    script(
        &root.0.join("bin/vibe"),
        &format!(
            "C={}\nn=0\n[ -f \"$C\" ] && read n < \"$C\"\necho $((n+1)) > \"$C\"\necho \"vibe $*\" >> \"$HF_ARGV_LOG\"\ncase $n in\n0) echo 'MCP server `harflow` is already configured.';;\n1) echo 'Removed MCP server `harflow`.';;\n*) echo 'Added MCP server `harflow`.';;\nesac",
            counter.display()
        ),
    );
    let config = root.0.join("home/.vibe/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "x = 1\n").unwrap();
    let ran = run(&root, &["--client", "vibe"], &[]);
    assert_eq!(ran.exit, 0, "{}{}", ran.stdout, ran.stderr);
    assert!(
        ran.stdout
            .contains("the previous entry was removed; add command succeeded")
    );
    assert_eq!(log(&root).lines().count(), 3);
    let names: Vec<_> = fs::read_dir(config.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}
