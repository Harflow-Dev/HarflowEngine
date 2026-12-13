#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Black-box tests of `harflow-ctl mcp-allowlist` reads and usage on temporary roots, with a
//! controlled environment and fake `opencode` scripts. Runs on macOS and Linux.
mod mcp_allowlist_support;
use mcp_allowlist_support::{
    Root,
    harness::{ctl, inventory, result_of, script, write},
};
use std::{
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    process::{Command, Stdio},
};

#[test]
fn codex_read_in_json_and_text_names_only_the_detail_in_text() {
    let root = Root::new("mcp-codex");
    write(
        &root,
        "home/.codex/config.toml",
        "[mcp_servers.zeta]\ncommand = \"z\"\ndefault_tools_approval_mode = \"approve\"\n\
         [mcp_servers.\"\u{e9} x\".tools.\"\u{1f600}\"]\napproval_mode = \"approve\"\n",
    );
    let json = result_of(&ctl(
        &root,
        &["mcp-allowlist", "--backend", "codex", "--json"],
        &[],
    ));
    let want = format!(
        "{{\"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"0.0.13+rust\", \"result\": {{\"backend\": \"codex\", \"config_path\": \"{}/home/.codex/config.toml\", \"detail\": \"Global rules apply to future sessions. Harness deny rules and project overrides still apply.\", \"entries\": [\"zeta/*\", \"\\u00e9 x/\\ud83d\\ude00\"], \"supported\": true}}, \"v\": 1}}\n",
        root.text()
    );
    assert_eq!(json, want);
    let text = result_of(&ctl(&root, &["mcp-allowlist", "--backend", "codex"], &[]));
    assert_eq!(
        text,
        "Global rules apply to future sessions. Harness deny rules and project overrides still apply.\n"
    );
}

#[test]
fn reads_create_nothing_and_work_with_worker_markers_set() {
    let root = Root::new("mcp-nothing");
    let before = inventory(&root.0);
    for backend in [
        "claude",
        "codex",
        "vibe",
        "antigravity",
        "cursor",
        "opencode",
    ] {
        let ran = ctl(
            &root,
            &["mcp-allowlist", "--backend", backend, "--json"],
            &[("HARFLOW_TASK_ID", "foreign"), ("PB_DEPTH", "x")],
        );
        assert_eq!(ran.exit, 0, "{backend}: {}", ran.stderr);
    }
    assert_eq!(inventory(&root.0), before);
}

#[test]
fn vibe_detail_has_its_prefix_and_missing_files_read_empty() {
    let root = Root::new("mcp-vibe");
    let out = result_of(&ctl(&root, &["mcp-allowlist", "--backend", "vibe"], &[]));
    assert_eq!(
        out,
        "Vibe requires individual server/tool entries. Global rules apply to future sessions. Harness deny rules and project overrides still apply.\n"
    );
}

#[test]
fn opencode_probe_decides_support_and_cursor_is_never_read() {
    let root = Root::new("mcp-opencode");
    let none = result_of(&ctl(
        &root,
        &["mcp-allowlist", "--backend", "opencode"],
        &[],
    ));
    assert_eq!(
        none,
        "Install OpenCode before editing its native approval configuration.\n"
    );
    for (version, want) in [
        ("1.18.34", "Global rules apply"),
        (
            "2.0.1",
            "This OpenCode version uses a different permissions schema",
        ),
        (
            "unknown",
            "Could not verify the installed OpenCode permissions schema.",
        ),
    ] {
        script(&root, "opencode", &format!("echo {version}"));
        let out = result_of(&ctl(
            &root,
            &["mcp-allowlist", "--backend", "opencode"],
            &[],
        ));
        assert!(out.starts_with(want), "{version}: {out}");
    }
    write(&root, "home/.cursor/mcp.json", "{bad");
    let cursor = result_of(&ctl(
        &root,
        &["mcp-allowlist", "--backend", "cursor", "--json"],
        &[],
    ));
    assert!(cursor.contains("\"supported\": false") && cursor.contains("\"entries\": []"));
}

#[test]
fn opencode_with_a_runaway_version_output_is_unverified() {
    let root = Root::new("mcp-runaway");
    script(
        &root,
        "opencode",
        "head -c 3000000 /dev/zero | tr '\\0' 'x'; echo 1.2.0",
    );
    let out = result_of(&ctl(
        &root,
        &["mcp-allowlist", "--backend", "opencode"],
        &[("PATH", "{root}/bin:/usr/bin:/bin")],
    ));
    assert_eq!(
        out,
        "Could not verify the installed OpenCode permissions schema.\n"
    );
}

#[test]
fn usage_errors_are_exit_two_and_json_when_requested() {
    let root = Root::new("mcp-usage");
    let cases: [(&[&str], &str); 4] = [
        (
            &["mcp-allowlist", "--json"],
            "harflow-ctl mcp-allowlist: error: the following arguments are required: --backend\n",
        ),
        (
            &["mcp-allowlist", "--backend", "nope", "--json"],
            "harflow-ctl mcp-allowlist: error: argument --backend: invalid choice: 'nope' (choose from 'claude', 'codex', 'opencode', 'vibe', 'antigravity', 'cursor')\n",
        ),
        (
            &[
                "mcp-allowlist",
                "--backend",
                "codex",
                "--allow",
                "a/b",
                "--remove",
                "a/b",
                "--json",
            ],
            "harflow-ctl mcp-allowlist: error: argument --remove: not allowed with argument --allow\n",
        ),
        (
            &["mcp-allowlist", "--backend", "codex", "stray", "--json"],
            "harflow-ctl: error: unrecognized arguments: stray\n",
        ),
    ];
    for (argv, stderr) in cases {
        let ran = ctl(&root, argv, &[]);
        assert_eq!((ran.exit, ran.stderr.as_str()), (2, stderr), "{argv:?}");
        assert!(ran.stdout.contains("\"code\": \"usage\""), "{}", ran.stdout);
    }
    let plain = ctl(&root, &["mcp-allowlist", "--backend", "nope"], &[]);
    assert_eq!((plain.exit, plain.stdout.as_str()), (2, ""));
}

#[test]
fn the_state_root_is_checked_before_arguments_but_not_for_help() {
    let root = Root::new("mcp-root");
    let bad = ctl(
        &root,
        &["mcp-allowlist"],
        &[("HARFLOW_STATE_ROOT", "relative")],
    );
    assert_eq!(bad.exit, 2);
    assert!(
        bad.stderr
            .starts_with("harflow-ctl: error: Invalid state root"),
        "{}",
        bad.stderr
    );
    let help = ctl(
        &root,
        &["mcp-allowlist", "-h"],
        &[("HARFLOW_STATE_ROOT", "relative")],
    );
    assert_eq!(help.exit, 0);
    assert!(
        help.stdout
            .starts_with("usage: harflow-ctl mcp-allowlist [-h] --backend\n")
    );
}

#[test]
fn environment_values_that_are_not_utf8_are_allowlist_errors() {
    let root = Root::new("mcp-env-bytes");
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args(["mcp-allowlist", "--backend", "codex", "--json"])
        .env_clear()
        .env("HOME", root.0.join("home"))
        .env("HARFLOW_STATE_ROOT", root.0.join("state"))
        .env("CODEX_HOME", OsString::from_vec(vec![0xff]))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("CODEX_HOME is not valid UTF-8")
    );
    let unset = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args(["mcp-allowlist", "--backend", "codex"])
        .env_clear()
        .env("HARFLOW_STATE_ROOT", root.0.join("state"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(unset.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(unset.stderr).unwrap(),
        "harflow-ctl: error: Could not determine home directory.\n"
    );
}

#[test]
fn wrongly_shaped_configurations_are_allowlist_errors_not_empty_answers() {
    let root = Root::new("mcp-shapes");
    for (backend, path, text, message) in [
        (
            "claude",
            "home/.claude/settings.json",
            "{\"permissions\": null}",
            "'NoneType' object has no attribute 'get'",
        ),
        (
            "claude",
            "home/.claude/settings.json",
            "{\"permissions\": {\"allow\": [1]}}",
            "'int' object is not subscriptable",
        ),
        (
            "codex",
            "home/.codex/config.toml",
            "[mcp_servers.a]\ntools = 3\n",
            "'Integer' object has no attribute 'items'",
        ),
        (
            "vibe",
            "home/.vibe/config.toml",
            "tools = 1\n",
            "'Integer' object has no attribute 'items'",
        ),
    ] {
        write(&root, path, text);
        let ran = ctl(
            &root,
            &["mcp-allowlist", "--backend", backend, "--json"],
            &[],
        );
        assert_eq!(ran.exit, 1, "{backend}");
        assert!(
            ran.stdout.contains(&format!(
                "\"code\": \"allowlist_error\", \"message\": \"{message}\""
            )),
            "{}",
            ran.stdout
        );
        assert_eq!(ran.stderr, format!("harflow-ctl: error: {message}\n"));
    }
    script(&root, "opencode", "echo 1.2.0");
    write(
        &root,
        "home/.config/opencode/opencode.json",
        "{\"permission\": \"ask\"}",
    );
    let ran = ctl(
        &root,
        &["mcp-allowlist", "--backend", "opencode", "--json"],
        &[],
    );
    assert!(
        ran.stdout.contains("'str' object has no attribute 'items'"),
        "{}",
        ran.stdout
    );
}

#[test]
fn newlines_are_normalized_for_every_read() {
    let root = Root::new("mcp-newlines");
    write(
        &root,
        "home/.claude/settings.json",
        "{ // comment\r\"permissions\": {\"allow\": [\"mcp__a__b\"]}}",
    );
    write(
        &root,
        "home/.codex/config.toml",
        "[mcp_servers.a]\r\ndefault_tools_approval_mode = \"approve\"\r\n",
    );
    write(
        &root,
        "home/.vibe/config.toml",
        "[[mcp_servers]]\rname = \"s\"\r[tools.s_t]\rpermission = \"always\"\r",
    );
    for (backend, entry) in [("claude", "a/b"), ("codex", "a/*"), ("vibe", "s/t")] {
        let out = result_of(&ctl(
            &root,
            &["mcp-allowlist", "--backend", backend, "--json"],
            &[],
        ));
        assert!(
            out.contains(&format!("\"entries\": [\"{entry}\"]")),
            "{backend}: {out}"
        );
    }
}

#[test]
fn an_unreadable_preferred_opencode_file_is_an_error_not_absence() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = Root::new("mcp-eacces");
    script(&root, "opencode", "echo 1.2.0");
    write(&root, "home/.config/opencode/opencode.json", "{}");
    let locked = root.0.join("locked");
    std::fs::create_dir(&locked).unwrap();
    symlink(
        locked.join("x"),
        root.0.join("home/.config/opencode/opencode.jsonc"),
    )
    .unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let probe_denied =
        std::fs::metadata(locked.join("x")).is_err_and(|e| e.raw_os_error() == Some(13));
    let ran = ctl(
        &root,
        &["mcp-allowlist", "--backend", "opencode", "--json"],
        &[],
    );
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if probe_denied {
        assert_eq!(ran.exit, 1, "{}", ran.stdout);
        let path = format!("{}/home/.config/opencode/opencode.jsonc", root.text());
        assert_eq!(
            ran.stderr,
            format!("harflow-ctl: error: [Errno 13] Permission denied: '{path}'\n")
        );
    }
}
