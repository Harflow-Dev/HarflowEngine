//! Scenario runs, result trees and normalization shared by the `harflow-setup` install tests.
//! Every run is confined: the test-only confinement variable, HOME, PATH, the state root and every
//! override sit inside the scenario root, and the fake CLIs there only log their argv.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]
pub mod cli_differences;
pub mod differences;
pub mod replay;
pub mod tree;
pub mod vibe_differences;

use crate::setup_status_support::{Ran, Root, get, materialize, strings, text};
use hf_domain::workflow::json::Json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

pub const CONFINE: &str = "HARFLOW_SETUP_TEST_CONFINE_ROOT";

/// Runs `harflow-setup` with exactly `env` under umask 022, confined to `root`.
pub fn run_confined(root: &Root, argv: &[String], env: &[(String, String)]) -> Ran {
    let output = Command::new("/bin/sh")
        .args(["-c", "umask 022; exec \"$0\" \"$@\""])
        .arg(env!("CARGO_BIN_EXE_harflow-setup"))
        .args(argv)
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key, value)))
        .env(CONFINE, root.text())
        .current_dir(root.0.join("cwd"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    Ran {
        exit: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

/// Directories 0755 and files 0644 whatever the umask of this process.
pub fn settle_modes(path: &Path) {
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap().path();
        let meta = fs::symlink_metadata(&entry).unwrap();
        if entry.ends_with("bin") && entry.parent().is_some_and(|p| p.join("home").is_dir()) {
            continue;
        }
        if meta.is_dir() {
            fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();
            settle_modes(&entry);
        } else if meta.is_file() {
            fs::set_permissions(&entry, fs::Permissions::from_mode(0o644)).unwrap();
        }
    }
}

/// Makes every directory under `path` writable again so the root can be removed.
pub fn unlock(path: &Path) {
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let entry = entry.path();
        if fs::symlink_metadata(&entry).is_ok_and(|meta| meta.is_dir()) {
            let _ = fs::set_permissions(&entry, fs::Permissions::from_mode(0o755));
            unlock(&entry);
        }
    }
}

/// The scenario's argument lists (one, or one per run) and the environment of its runs.
pub fn prepare(root: &Root, scenario: &Json) -> (Vec<Vec<String>>, Vec<(String, String)>) {
    let (first, mut env) = materialize(root, scenario);
    settle_modes(&root.0);
    for (name, mode) in get(scenario, "modes")
        .and_then(Json::as_object)
        .map_or(&[][..], |object| object.entries())
    {
        let name = if name == "@desktop" {
            crate::setup_status_support::desktop_default().to_owned()
        } else {
            name.replace("{root}", root.text())
        };
        let mode = u32::from_str_radix(mode.as_str().unwrap(), 8).unwrap();
        fs::set_permissions(root.0.join(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    env.push(("HF_ARGV_LOG".into(), format!("{}/argv.log", root.text())));
    if !env.iter().any(|(key, _)| key == "HARFLOW_STATE_ROOT") {
        env.push((
            "HARFLOW_STATE_ROOT".into(),
            format!("{}/state", root.text()),
        ));
    }
    let runs = match get(scenario, "runs").and_then(Json::as_array) {
        None => vec![first],
        Some(runs) => runs
            .iter()
            .map(|run| {
                strings(Some(run))
                    .iter()
                    .map(|arg| arg.replace("{root}", root.text()))
                    .collect()
            })
            .collect(),
    };
    (runs, env)
}

/// The platform's spelling of the macOS capture: the default desktop config location.
pub fn platform_spelling(text: &str) -> String {
    if cfg!(target_os = "macos") {
        text.to_owned()
    } else {
        tree::linux_spelling(text)
    }
}

pub fn scenario_id(scenario: &Json) -> &str {
    text(scenario, "id").unwrap()
}

/// Fake CLIs and the environment of a confined run, shared by the black-box tests.
pub fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A root with a fake server and a Cursor CLI that appends its argv to `$HF_ARGV_LOG`. The log path
/// reaches the script through the environment, never through interpolation into shell code.
pub fn rig(label: &str) -> Root {
    rig_at(Root::new(label))
}

pub fn rig_at(root: Root) -> Root {
    script(&root.0.join("bin/harflow-server"), "exit 0");
    script(
        &root.0.join("bin/cursor-agent"),
        "echo \"$@\" >> \"$HF_ARGV_LOG\"\nif [ \"$1\" = --version ]; then echo 2026.10.22-27dcf5f; fi",
    );
    root
}

pub fn env(root: &Root, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut vars = vec![
        ("HOME".to_owned(), format!("{}/home", root.text())),
        ("PATH".to_owned(), format!("{}/bin", root.text())),
        (
            "HARFLOW_STATE_ROOT".to_owned(),
            format!("{}/state", root.text()),
        ),
        (
            "HF_ARGV_LOG".to_owned(),
            format!("{}/argv.log", root.text()),
        ),
    ];
    vars.extend(
        extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    vars
}

pub fn run(root: &Root, args: &[&str], extra: &[(&str, &str)]) -> Ran {
    let argv: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    run_confined(root, &argv, &env(root, extra))
}

pub fn desktop_default(root: &Root) -> std::path::PathBuf {
    root.0.join(crate::setup_status_support::desktop_default())
}
