//! Process runs and JSON-line normalization shared by the `harflow-ctl mcp-allowlist` black-box
//! tests. Scenario materialization is the one `harflow-setup`'s corpus uses.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]
#[path = "../setup_status_support/mod.rs"]
pub mod base;
pub mod differences;
pub mod harness;
pub mod order;

#[allow(unused_imports)]
pub use base::{Root, get, read_json, text};
use hf_domain::workflow::json::Json;
use std::process::{Command, Stdio};

pub struct Ran {
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
}

/// The scenario's files, scripts, arguments and environment; the state root defaults to
/// `<root>/state` unless the scenario sets `HARFLOW_STATE_ROOT`.
pub fn materialize(root: &Root, scenario: &Json) -> (Vec<String>, Vec<(String, String)>) {
    let (argv, mut env) = base::materialize(root, scenario);
    if !env.iter().any(|(key, _)| key == "HARFLOW_STATE_ROOT") {
        env.push((
            "HARFLOW_STATE_ROOT".into(),
            format!("{}/state", root.text()),
        ));
    }
    (argv, env)
}

/// Runs the built `harflow-ctl` with exactly `env`, in `root/cwd`, with a closed stdin.
pub fn run_ctl(root: &Root, argv: &[String], env: &[(String, String)]) -> Ran {
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args(argv)
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key, value)))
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

/// The scenario root as `<ROOT>` and the product version as `<VERSION>`.
pub fn normalize(text: &str, root: &Root) -> String {
    let text = text.replace(root.text(), "<ROOT>");
    let marker = "\"product_version\": \"";
    match text.find(marker) {
        None => text,
        Some(at) => {
            let start = at + marker.len();
            let end = text[start..].find('"').map_or(text.len(), |n| start + n);
            format!("{}<VERSION>{}", &text[..start], &text[end..])
        }
    }
}
