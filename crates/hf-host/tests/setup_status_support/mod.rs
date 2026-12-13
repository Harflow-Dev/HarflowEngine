//! Scenario materialization and process runs shared by the `harflow-setup` black-box tests.
//! The scenario description is the one the Python reference was run against.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]
pub mod differences;

use hf_domain::workflow::json::Json;
use hf_interfaces::workflow::json_text::{Limits, parse_with};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A temporary root that is removed when dropped. Its path is canonical.
pub struct Root(pub PathBuf);

impl Root {
    pub fn new(label: &str) -> Self {
        let number = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("hf-setup-{label}-{}-{number}", std::process::id()));
        for folder in ["home", "cwd", "bin"] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        Self(fs::canonicalize(&base).unwrap())
    }

    pub fn text(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn read_json(relative: &str) -> Json {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    let text = fs::read_to_string(path).unwrap();
    parse_with(
        &text,
        Limits {
            max_bytes: usize::MAX,
            max_depth: 4096,
        },
    )
    .unwrap()
}

pub fn get<'a>(value: &'a Json, key: &str) -> Option<&'a Json> {
    value.as_object().and_then(|object| object.get(key))
}

pub fn text<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    get(value, key).and_then(Json::as_str)
}

pub fn strings(value: Option<&Json>) -> Vec<String> {
    value
        .and_then(Json::as_array)
        .map_or_else(Vec::new, |items| {
            items
                .iter()
                .map(|item| item.as_str().unwrap().to_owned())
                .collect()
        })
}

fn sub(text: &str, root: &Root) -> String {
    text.replace("{root}", root.text())
}

/// The default desktop config location under `home` for this platform.
pub fn desktop_default() -> &'static str {
    if cfg!(target_os = "macos") {
        "home/Library/Application Support/Claude/claude_desktop_config.json"
    } else {
        "home/.config/Claude/claude_desktop_config.json"
    }
}

fn write_script(path: &Path, body: &str, mode: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn write_file(path: &Path, spec: &Json, root: &Root) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    if let Some(body) = spec.as_str() {
        fs::write(path, sub(body, root)).unwrap();
    } else if let Some(hex) = text(spec, "hex") {
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        fs::write(path, bytes).unwrap();
    } else if let Some(target) = text(spec, "symlink") {
        symlink(sub(target, root), path).unwrap();
    } else if get(spec, "dir").is_some() {
        fs::create_dir_all(path).unwrap();
    } else if let Some(body) = text(spec, "exec") {
        write_script(path, &sub(body, root), 0o755);
    } else {
        panic!("unknown file spec");
    }
}

/// Writes the scenario's files and scripts under `root`; returns its argument list and environment.
pub fn materialize(root: &Root, scenario: &Json) -> (Vec<String>, Vec<(String, String)>) {
    for (name, spec) in get(scenario, "files")
        .and_then(Json::as_object)
        .map_or(&[][..], |o| o.entries())
    {
        let name = if name == "@desktop" {
            desktop_default().to_owned()
        } else {
            sub(name, root)
        };
        write_file(&root.0.join(name), spec, root);
    }
    for (name, spec) in get(scenario, "bins")
        .and_then(Json::as_object)
        .map_or(&[][..], |o| o.entries())
    {
        let path = root.0.join("bin").join(name);
        match (spec.as_str(), text(spec, "symlink")) {
            (Some(body), _) => write_script(&path, &sub(body, root), 0o755),
            (_, Some(target)) => symlink(target, &path).unwrap(),
            _ => {
                let mode = get(spec, "mode")
                    .and_then(Json::as_int)
                    .and_then(|n| n.to_i64())
                    .unwrap();
                write_script(
                    &path,
                    &sub(text(spec, "body").unwrap(), root),
                    u32::try_from(mode).unwrap(),
                );
            }
        }
    }
    let mut env = vec![("HOME".to_owned(), format!("{}/home", root.text()))];
    let path = match get(scenario, "path") {
        None => Some(vec![format!("{}/bin", root.text())]),
        Some(Json::Null) => None,
        other => Some(strings(other).iter().map(|dir| sub(dir, root)).collect()),
    };
    env.extend(path.map(|dirs| ("PATH".to_owned(), dirs.join(":"))));
    for (key, value) in get(scenario, "env")
        .and_then(Json::as_object)
        .map_or(&[][..], |o| o.entries())
    {
        env.retain(|(name, _)| name != key);
        env.push((key.clone(), sub(value.as_str().unwrap(), root)));
    }
    for name in strings(get(scenario, "env_unset")) {
        env.retain(|(key, _)| *key != name);
    }
    (
        strings(get(scenario, "argv"))
            .iter()
            .map(|arg| sub(arg, root))
            .collect(),
        env,
    )
}

pub struct Ran {
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Runs the built `harflow-setup` with exactly `env`, in `root/cwd`, with a closed stdin.
pub fn run_setup(root: &Root, argv: &[String], env: &[(String, String)]) -> Ran {
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-setup"))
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
