#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! The offline inventory checks executable presence without starting a backend.
#[path = "setup_status_support/mod.rs"]
mod support;

use std::{
    ffi::{OsStr, OsString},
    fs,
    os::unix::{ffi::OsStringExt, fs::PermissionsExt},
    path::Path,
    process::{Command, Output, Stdio},
};
use support::Root;

fn ctl(root: &Root, args: &[&str], path: &OsStr, state: &OsStr) -> Output {
    Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args(args)
        .env_clear()
        .env("HOME", root.0.join("home"))
        .env("PATH", path)
        .env("HARFLOW_STATE_ROOT", state)
        .env("MARKER", root.0.join("marker"))
        .current_dir(root.0.join("cwd"))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn fake(path: &Path, mode: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "#!/bin/sh\n: > \"$MARKER\"\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn check_plain(output: &Output, expected: &str) {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes());
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn presence_is_advisory_and_never_executes_the_backend() {
    let root = Root::new("backends-presence");
    let binary = root.0.join("bin/claude");
    let state = root.0.join("state");
    let marker = root.0.join("marker");
    fake(&binary, 0o755);
    let bin = root.0.join("bin");
    fake(&bin.join("codex"), 0o755);
    check_plain(
        &ctl(&root, &["backends"], bin.as_os_str(), state.as_os_str()),
        "claude  installed\n",
    );
    assert!(!marker.exists());
    assert!(!state.exists());

    let control = Command::new(&binary)
        .env_clear()
        .env("MARKER", &marker)
        .status()
        .unwrap();
    assert!(control.success() && marker.exists());
    fs::remove_file(marker).unwrap();

    fs::set_permissions(&binary, fs::Permissions::from_mode(0o644)).unwrap();
    check_plain(
        &ctl(&root, &["backends"], bin.as_os_str(), state.as_os_str()),
        "claude  not found on PATH\n",
    );
    fs::remove_file(binary).unwrap();
    check_plain(
        &ctl(&root, &["backends"], bin.as_os_str(), state.as_os_str()),
        "claude  not found on PATH\n",
    );
    assert!(!state.exists());
}

#[test]
fn root_validation_precedes_arguments_except_for_help() {
    let root = Root::new("backends-root");
    let bin = root.0.join("bin");
    let missing = root.0.join("state");
    check_plain(
        &ctl(&root, &["backends"], bin.as_os_str(), missing.as_os_str()),
        "claude  not found on PATH\n",
    );
    assert!(!missing.exists());

    let invalid = ctl(
        &root,
        &["backends", "--unknown"],
        bin.as_os_str(),
        OsStr::new("relative"),
    );
    assert_eq!(invalid.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&invalid.stderr)
            .starts_with("harflow-ctl: error: Invalid state root")
    );
    let help = ctl(
        &root,
        &["backends", "-h"],
        bin.as_os_str(),
        OsStr::new("relative"),
    );
    assert_eq!(help.status.code(), Some(0));
    let help_text = String::from_utf8(help.stdout).unwrap();
    assert!(help_text.starts_with("usage: harflow-ctl backends"));
    assert!(help_text.contains("PATH"));
}

#[test]
fn unknown_argument_is_rejected_without_creating_state_root() {
    let root = Root::new("backends-unknown-argument");
    let bin = root.0.join("bin");
    let state = root.0.join("state");
    fake(&bin.join("claude"), 0o755);
    let output = ctl(
        &root,
        &["backends", "--unknown"],
        bin.as_os_str(),
        state.as_os_str(),
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("unrecognized arguments: --unknown"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("claude"));
    assert!(!state.exists());
}

#[test]
fn non_utf8_path_entries_do_not_hide_later_entries() {
    let root = Root::new("backends-path-bytes");
    fake(&root.0.join("bin/claude"), 0o755);
    let mut path = root.0.as_os_str().as_encoded_bytes().to_vec();
    path.extend_from_slice(b"/missing-\xff:");
    path.extend_from_slice(root.0.join("bin").as_os_str().as_encoded_bytes());
    let state = root.0.join("state");
    check_plain(
        &ctl(
            &root,
            &["backends"],
            &OsString::from_vec(path),
            state.as_os_str(),
        ),
        "claude  installed\n",
    );
    assert!(!root.0.join("marker").exists());
    assert!(!state.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_directory_is_skipped_by_the_shared_lookup() {
    let root = Root::new("backends-non-utf8-directory");
    let directory = root.0.join(OsString::from_vec(b"bin-\xff".to_vec()));
    fake(&directory.join("claude"), 0o755);
    let state = root.0.join("state");
    check_plain(
        &ctl(
            &root,
            &["backends"],
            directory.as_os_str(),
            state.as_os_str(),
        ),
        "claude  not found on PATH\n",
    );
    assert!(!root.0.join("marker").exists());
    assert!(!state.exists());
}
