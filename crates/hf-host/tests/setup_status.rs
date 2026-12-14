#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Black-box behaviour of `harflow-setup` that the replayed Python corpus cannot show: nothing is
//! written, bounded probes, refusals specific to this engine and non-UTF-8 input.
mod setup_status_support;
use setup_status_support::{Ran, Root, run_setup};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command, time::Instant};

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn env(root: &Root) -> Vec<(String, String)> {
    vec![
        ("HOME".into(), format!("{}/home", root.text())),
        ("PATH".into(), format!("{}/bin", root.text())),
    ]
}

fn status(root: &Root, extra: &[&str]) -> Ran {
    let mut argv: Vec<String> = ["--status", "--json"].map(str::to_owned).to_vec();
    argv.extend(extra.iter().map(|arg| (*arg).to_owned()));
    run_setup(root, &argv, &env(root))
}

fn tree(path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap().path();
        out.push(entry.to_string_lossy().into_owned());
        if entry.is_dir() {
            out.extend(tree(&entry));
        }
    }
    out.sort();
    out
}

#[test]
fn status_creates_and_changes_nothing_including_a_missing_state_root() {
    let root = Root::new("readonly");
    script(&root.0.join("bin/harflow-server"), "exit 0");
    script(&root.0.join("bin/codex"), "printf '[]'");
    fs::write(root.0.join("home/.claude.json"), "{}").unwrap();
    let before = tree(&root.0);
    let mut vars = env(&root);
    vars.push((
        "HARFLOW_STATE_ROOT".into(),
        format!("{}/state", root.text()),
    ));
    let argv: Vec<String> = ["--status", "--json"].map(str::to_owned).to_vec();
    let ran = run_setup(&root, &argv, &vars);
    assert_eq!(ran.exit, 0, "{}", ran.stderr);
    assert_eq!(tree(&root.0), before);
    assert!(!root.0.join("state").exists() && !root.0.join("home/.harflow").exists());
}

#[test]
fn unset_home_is_a_setup_error_and_never_falls_back_to_a_real_home() {
    let root = Root::new("nohome");
    let ran = run_setup(
        &root,
        &["--status".into(), "--json".into()],
        &[("PATH".into(), "/usr/bin:/bin".into())],
    );
    assert_eq!(ran.exit, 1);
    assert_eq!(ran.stderr, "error: Could not determine home directory.\n");
    assert!(
        ran.stdout.contains("\"code\": \"setup_error\""),
        "{}",
        ran.stdout
    );
}

#[test]
fn an_argument_that_is_not_utf8_is_a_usage_error_naming_its_position() {
    use std::os::unix::ffi::OsStrExt;
    let root = Root::new("argv");
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-setup"))
        .arg("--json")
        .arg(std::ffi::OsStr::from_bytes(b"--client=\xff"))
        .env_clear()
        .env("HOME", root.0.join("home"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        stderr,
        "harflow-setup: error: argument 2 is not valid UTF-8\n"
    );
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("\"code\": \"usage\"")
    );
}

#[test]
fn environment_that_is_not_utf8_is_reported_per_client() {
    use std::os::unix::ffi::OsStrExt;
    let root = Root::new("env");
    script(&root.0.join("bin/claude"), "exit 0");
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-setup"))
        .args(["--status", "--json", "--client", "claude-code"])
        .env_clear()
        .env("HOME", root.0.join("home"))
        .env("PATH", root.0.join("bin"))
        .env("CLAUDE_CONFIG_DIR", std::ffi::OsStr::from_bytes(b"/x\xff"))
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stdout.contains("\"error\": \"CLAUDE_CONFIG_DIR is not valid UTF-8\""),
        "{stdout}"
    );
}

#[test]
fn a_flooding_codex_is_an_explicit_error_and_its_output_is_never_parsed() {
    let root = Root::new("flood");
    script(
        &root.0.join("bin/codex"),
        "i=0; while [ $i -lt 1100 ]; do printf '%01000d' 0; i=$((i+1)); done",
    );
    let ran = status(&root, &["--client", "codex"]);
    assert_eq!(ran.exit, 1);
    assert!(
        ran.stdout
            .contains("\"error\": \"`codex mcp list --json` printed more than 1 MiB of output\""),
        "{}",
        ran.stdout
    );
}

#[test]
fn a_descendant_holding_the_pipe_open_cannot_stall_the_status_run() {
    let root = Root::new("held");
    script(&root.0.join("bin/codex"), "/bin/sleep 30 &\nprintf '[]'");
    let started = Instant::now();
    let ran = status(&root, &["--client", "codex"]);
    assert!(
        started.elapsed().as_secs() < 12,
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(ran.exit, 0, "{}", ran.stdout);
    assert!(
        ran.stdout.contains("\"installed\": false"),
        "{}",
        ran.stdout
    );
}

#[test]
fn a_cursor_probe_that_floods_is_not_cursor() {
    let root = Root::new("cursor-flood");
    script(
        &root.0.join("bin/cursor-agent"),
        "i=0; while [ $i -lt 1100 ]; do printf '%01000d' 0; i=$((i+1)); done; echo 2026.10.22-ab",
    );
    let ran = status(&root, &["--client", "cursor"]);
    assert_eq!(ran.exit, 0);
    assert!(
        ran.stdout.contains("\"available\": false"),
        "{}",
        ran.stdout
    );
}

#[test]
fn a_symlinked_cli_runs_through_the_path_entry() {
    let root = Root::new("symlink");
    script(&root.0.join("real/codex-real"), "printf '[]'");
    std::os::unix::fs::symlink(root.0.join("real/codex-real"), root.0.join("bin/codex")).unwrap();
    let ran = status(&root, &["--client", "codex"]);
    assert_eq!(ran.exit, 0, "{}", ran.stdout);
    assert!(
        ran.stdout.contains("\"installed\": false"),
        "{}",
        ran.stdout
    );
}

#[test]
fn a_missing_home_directory_is_reported_by_the_codex_row_not_a_panic() {
    let root = Root::new("nocwd");
    script(&root.0.join("bin/codex"), "printf '[]'");
    fs::remove_dir_all(root.0.join("home")).unwrap();
    let ran = status(&root, &["--client", "codex"]);
    assert_eq!(ran.exit, 1);
    let want = format!(
        "could not run codex: [Errno 2] No such file or directory: PosixPath('{}/home')",
        root.text()
    );
    assert!(ran.stdout.contains(&want), "{}", ran.stdout);
}

#[test]
fn setup_v1_is_advertised_on_unix_after_every_client_is_served() {
    let root = Root::new("capability");
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args(["version-info", "--json"])
        .env_clear()
        .env("HOME", root.0.join("home"))
        .env("HARFLOW_STATE_ROOT", root.0.join("state"))
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("ctl.v1"), "{stdout}");
    let ctl = stdout.find("\"ctl.v1\"").unwrap();
    let setup = stdout.find("\"setup.v1\"").unwrap();
    let version_info = stdout.find("\"version-info.v1\"").unwrap();
    assert!(ctl < setup && setup < version_info, "{stdout}");
}

#[test]
fn an_escaped_descendant_holding_stdout_is_an_unfinished_capture_row_error() {
    if !Path::new("/usr/bin/perl").exists() {
        return;
    }
    let root = Root::new("escaped");
    script(
        &root.0.join("bin/codex"),
        "/usr/bin/perl -e 'use POSIX qw(setsid); exit 0 if fork(); setsid(); sleep 6'\nprintf '[]'",
    );
    let started = Instant::now();
    let ran = status(&root, &["--client", "codex"]);
    assert!(
        started.elapsed().as_secs() < 12,
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(ran.exit, 1, "{}", ran.stdout);
    assert!(
        ran.stdout
            .contains("\"error\": \"`codex mcp list --json` output did not finish\""),
        "{}",
        ran.stdout
    );
}

#[test]
fn path_entries_that_are_not_utf8_are_dropped_and_a_remaining_empty_entry_is_the_working_directory()
{
    use std::os::unix::ffi::OsStrExt;
    let root = Root::new("pathlist");
    script(&root.0.join("cwd/harflow-server"), "exit 0");
    let path = std::ffi::OsStr::from_bytes(b"/x\xff::");
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-setup"))
        .args(["--status", "--json", "--client", "codex"])
        .env_clear()
        .env("HOME", root.0.join("home"))
        .env("PATH", path)
        .current_dir(root.0.join("cwd"))
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains(&format!(
            "\"server_path\": \"{}/cwd/harflow-server\"",
            root.text()
        )),
        "{stdout}"
    );
    let empty = Command::new(env!("CARGO_BIN_EXE_harflow-setup"))
        .args(["--status", "--json", "--client", "codex"])
        .env_clear()
        .env("HOME", root.0.join("home"))
        .env("PATH", "")
        .current_dir(root.0.join("cwd"))
        .output()
        .unwrap();
    assert!(
        String::from_utf8(empty.stdout)
            .unwrap()
            .contains("\"server_path\": null")
    );
}
