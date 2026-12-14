#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Black-box behaviour of `harflow-setup` install, `--dry-run` and `--uninstall` that the replayed
//! Python corpus cannot show: the test-only write confinement, refusals that touch nothing and
//! the order of checks around them (the interim refusal is unreachable now that every client is
//! served; its text and check remain until P28c3). Every run is confined to a temporary root; the fake CLIs there only log their argv.
mod setup_install_support;
mod setup_status_support;
use setup_install_support::{desktop_default, env, rig, rig_at, run, tree::snapshot, unlock};
use setup_status_support::Root;
use std::fs;

#[test]
fn every_selection_reaches_the_gate_before_any_effect_now_that_every_client_is_served() {
    for selection in [
        &[][..],
        &["--client", "all"],
        &["--client", "claude-desktop,vibe"],
        &["--client", "codex,opencode"],
        &["--client", "vibe"],
        &["--client", "opencode"],
    ] {
        for action in [&[][..], &["--uninstall"]] {
            let root = rig("gate-all-served");
            let before = snapshot(&root);
            let mut args: Vec<&str> = selection.to_vec();
            args.extend(action);
            let ran = run(&root, &args, &[("HARFLOW_DEPTH", "x")]);
            assert_eq!(ran.exit, 1, "{args:?}");
            assert!(
                ran.stderr
                    .starts_with("error: HARFLOW_DEPTH is malformed; "),
                "{args:?}: {}",
                ran.stderr
            );
            assert_eq!(ran.stdout, "");
            assert_eq!(snapshot(&root), before, "{args:?}");
            assert!(!root.0.join("argv.log").exists());
        }
    }
}

#[test]
fn status_still_reports_all_seven_clients_whatever_the_markers_say() {
    let root = rig("status-seven");
    let ran = run(
        &root,
        &["--status", "--json"],
        &[("HARFLOW_DEPTH", "x"), ("HARFLOW_TASK_ID", "abc")],
    );
    assert_eq!(ran.exit, 0, "{}", ran.stderr);
    assert_eq!(ran.stdout.matches("\"key\": ").count(), 7);
}

#[test]
fn selection_errors_precede_the_gate_and_every_effect() {
    let root = rig("interim-order");
    let unknown = run(&root, &["--client", "claude-desktop,nope"], &[]);
    assert!(
        unknown.stderr.starts_with("error: unknown client 'nope'"),
        "{}",
        unknown.stderr
    );
    let config = run(&root, &["--client", "codex", "--desktop-config", "x"], &[]);
    assert!(
        config
            .stderr
            .starts_with("error: a config path only applies to"),
        "{}",
        config.stderr
    );
    let dry = run(
        &root,
        &["--uninstall", "--dry-run", "--client", "codex"],
        &[],
    );
    assert_eq!(dry.exit, 2);
}

#[test]
fn every_gate_refusal_touches_nothing_not_even_the_state_root() {
    let cases: [&[(&str, &str)]; 8] = [
        &[("HARFLOW_DEPTH", "x")],
        &[("HARFLOW_DEPTH", "")],
        &[("PB_DEPTH", "1")],
        &[("HARFLOW_TASK_ID", "abc"), ("PB_TASK_ID", "abd")],
        &[("HARFLOW_TASK_ID", "bad.id")],
        &[("HARFLOW_TASK_ID", "abc")],
        &[("HARFLOW_ROOT_TASK_ID", "abc")],
        &[("PB_ROOT_TASK_ID", "abc")],
    ];
    for extra in cases {
        for action in [
            &["--client", "claude-desktop,cursor"][..],
            &["--client", "claude-desktop,cursor", "--uninstall"],
        ] {
            let root = rig("gate-nothing");
            fs::create_dir_all(desktop_default(&root).parent().unwrap()).unwrap();
            fs::write(desktop_default(&root), "{\"keep\": true}").unwrap();
            let before = snapshot(&root);
            let ran = run(&root, action, extra);
            assert_eq!(ran.exit, 1, "{extra:?} {}", ran.stdout);
            assert_eq!(ran.stdout, "");
            assert!(ran.stderr.starts_with("error: "), "{}", ran.stderr);
            assert_eq!(snapshot(&root), before, "{extra:?} {action:?}");
            assert!(!root.0.join("state").exists());
        }
    }
}

#[test]
fn a_worker_marker_that_is_not_utf8_is_a_malformed_depth() {
    use std::os::unix::ffi::OsStrExt;
    let root = rig("gate-bytes");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_harflow-setup"))
        .args(["--client", "claude-desktop", "--json"])
        .env_clear()
        .envs(env(&root, &[]))
        .env("HARFLOW_DEPTH", std::ffi::OsStr::from_bytes(b"1\xff"))
        .env("HARFLOW_SETUP_TEST_CONFINE_ROOT", root.text())
        .current_dir(root.0.join("cwd"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.starts_with("error: HARFLOW_DEPTH is malformed; "),
        "{stderr}"
    );
    assert!(!desktop_default(&root).exists());
}

#[test]
fn dry_run_skips_the_gate_and_still_looks_up_the_server() {
    let root = rig("dry-gate");
    let ran = run(
        &root,
        &["--client", "cursor", "--dry-run"],
        &[("HARFLOW_DEPTH", "x")],
    );
    assert_eq!(ran.exit, 0, "{}", ran.stderr);
    let bare = Root::new("dry-gate-bare");
    let missing = run(
        &bare,
        &["--client", "cursor", "--dry-run"],
        &[("HARFLOW_DEPTH", "x")],
    );
    assert!(
        missing
            .stderr
            .starts_with("error: `harflow-server` is not on PATH."),
        "{}",
        missing.stderr
    );
}

#[test]
fn nothing_outside_the_root_changes_and_the_argv_log_holds_only_expected_commands() {
    let root = rig("argv");
    let ran = run(&root, &["--client", "claude-desktop,cursor"], &[]);
    assert_eq!(ran.exit, 0, "{}", ran.stderr);
    let log = fs::read_to_string(root.0.join("argv.log")).unwrap();
    assert_eq!(log, "--version\n--version\nmcp enable harflow\n");
    let ran = run(
        &root,
        &["--client", "claude-desktop,cursor", "--uninstall"],
        &[],
    );
    assert_eq!(ran.exit, 0);
    let log = fs::read_to_string(root.0.join("argv.log")).unwrap();
    assert_eq!(log, "--version\n--version\nmcp enable harflow\n--version\n");
    unlock(&root.0);
}

#[test]
fn a_root_whose_path_contains_a_space_and_quotes_logs_argv_safely() {
    let base = std::env::temp_dir().join(format!("hf p28b 'space' {}", std::process::id()));
    for folder in ["home", "cwd", "bin"] {
        fs::create_dir_all(base.join(folder)).unwrap();
    }
    let root = rig_at(Root(fs::canonicalize(&base).unwrap()));
    let ran = run(&root, &["--client", "claude-desktop,cursor"], &[]);
    assert_eq!(ran.exit, 0, "{}{}", ran.stdout, ran.stderr);
    let log = fs::read_to_string(root.0.join("argv.log")).unwrap();
    assert_eq!(log, "--version\n--version\nmcp enable harflow\n");
}
