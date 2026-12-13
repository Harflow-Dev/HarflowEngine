#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Black-box tests of the `harflow-ctl mcp-allowlist` edit path: the mutation gate, then the
//! `human_only` refusal, with nothing created, read or probed. Runs on macOS and Linux.
mod mcp_allowlist_support;
use mcp_allowlist_support::{
    Root,
    harness::{ctl, inventory, script, write},
};
use std::{
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    process::{Command, Stdio},
};

#[test]
fn edits_refuse_as_human_only_without_creating_reading_or_probing_anything() {
    let root = Root::new("mcp-edit");
    write(&root, "home/.config/opencode/opencode.json", "{bad");
    script(
        &root,
        "opencode",
        &format!("touch {}/probed; echo 1.0.0", root.text()),
    );
    let before = inventory(&root.0);
    let want = "{\"error\": {\"code\": \"human_only\", \"message\": \"Only a verified human may change global MCP approval rules: positive human verification is not available in this engine yet\"}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"0.0.13+rust\", \"v\": 1}\n";
    for backend in [
        "claude",
        "codex",
        "vibe",
        "antigravity",
        "cursor",
        "opencode",
    ] {
        for args in [
            vec!["--allow", "a/b"],
            vec!["--remove", "a/*"],
            vec!["--allow="],
            vec!["--allow", "bad name"],
            vec!["--remove=../x"],
        ] {
            let mut argv = vec!["mcp-allowlist", "--backend", backend, "--json"];
            argv.extend(args);
            let ran = ctl(&root, &argv, &[]);
            assert_eq!((ran.exit, ran.stdout.as_str()), (1, want), "{argv:?}");
            assert_eq!(
                ran.stderr,
                "harflow-ctl: error: Only a verified human may change global MCP approval rules: positive human verification is not available in this engine yet\n"
            );
        }
    }
    assert_eq!(inventory(&root.0), before);
    assert!(!root.0.join("probed").exists());
}

#[test]
fn the_mutation_gate_wins_over_the_human_refusal() {
    let root = Root::new("mcp-gate");
    let before = inventory(&root.0);
    for (extra, message) in [
        (
            vec![("HARFLOW_TASK_ID", "0123")],
            "HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell",
        ),
        (
            vec![("HARFLOW_TASK_ID", "foreign")],
            "HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell",
        ),
        (
            vec![("HARFLOW_TASK_ID", "")],
            "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell",
        ),
        (
            vec![("PB_TASK_ID", "0123")],
            "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell",
        ),
        (
            vec![("HARFLOW_TASK_ID", "0123"), ("PB_TASK_ID", "0124")],
            "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell",
        ),
        (
            vec![("HARFLOW_DEPTH", "x")],
            "HARFLOW_DEPTH is malformed; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell",
        ),
        (
            vec![("PB_DEPTH", "")],
            "PB_DEPTH is malformed; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell",
        ),
        (
            vec![("HARFLOW_TASK_ID", "bad id")],
            "not a valid task id: 'bad id'",
        ),
        (
            vec![("HARFLOW_ROOT_TASK_ID", "0123")],
            "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell",
        ),
    ] {
        let ran = ctl(
            &root,
            &[
                "mcp-allowlist",
                "--backend",
                "codex",
                "--allow",
                "x/y",
                "--json",
            ],
            &extra,
        );
        assert_eq!(ran.exit, 1, "{extra:?}");
        let want = format!(
            "{{\"error\": {{\"code\": \"caller_undecidable\", \"message\": \"{message}\"}}, \"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"0.0.13+rust\", \"v\": 1}}\n"
        );
        assert_eq!(ran.stdout, want, "{extra:?}");
        assert_eq!(ran.stderr, format!("harflow-ctl: error: {message}\n"));
    }
    assert_eq!(inventory(&root.0), before);
}

#[test]
fn a_non_utf8_worker_marker_is_a_gate_refusal() {
    let root = Root::new("mcp-marker-bytes");
    for name in ["HARFLOW_TASK_ID", "PB_DEPTH"] {
        let output = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
            .args([
                "mcp-allowlist",
                "--backend",
                "codex",
                "--remove",
                "a/b",
                "--json",
            ])
            .env_clear()
            .env("HOME", root.0.join("home"))
            .env("HARFLOW_STATE_ROOT", root.0.join("state"))
            .env(name, OsString::from_vec(vec![0x66, 0xff]))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(
            stdout.contains("\"code\": \"caller_undecidable\""),
            "{name}: {stdout}"
        );
    }
}

#[test]
fn a_foreign_store_marker_does_not_matter_and_is_left_alone() {
    let root = Root::new("mcp-foreign");
    write(&root, "state/.harflow-store.json", "{\"x\": 1}");
    let before = inventory(&root.0);
    let read = ctl(
        &root,
        &["mcp-allowlist", "--backend", "claude", "--json"],
        &[],
    );
    assert_eq!(read.exit, 0);
    let edit = ctl(
        &root,
        &[
            "mcp-allowlist",
            "--backend",
            "claude",
            "--allow",
            "a/b",
            "--json",
        ],
        &[],
    );
    assert_eq!(edit.exit, 1);
    assert!(
        edit.stdout.contains("\"code\": \"human_only\""),
        "{}",
        edit.stdout
    );
    assert_eq!(inventory(&root.0), before);
}
