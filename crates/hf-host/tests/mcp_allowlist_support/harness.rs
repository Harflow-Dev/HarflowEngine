//! Helpers of the `harflow-ctl mcp-allowlist` black-box tests: a controlled environment under a
//! temporary root, file and script writers, and directory inventories.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]
use super::{Ran, Root, run_ctl};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

pub fn env_of(root: &Root, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut env = vec![
        ("HOME".to_owned(), format!("{}/home", root.text())),
        ("PATH".to_owned(), format!("{}/bin", root.text())),
        (
            "HARFLOW_STATE_ROOT".to_owned(),
            format!("{}/state", root.text()),
        ),
    ];
    for (key, value) in extra {
        env.retain(|(name, _)| name != key);
        env.push(((*key).to_owned(), value.replace("{root}", root.text())));
    }
    env
}

pub fn ctl(root: &Root, args: &[&str], extra: &[(&str, &str)]) -> Ran {
    let argv: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    run_ctl(root, &argv, &env_of(root, extra))
}

pub fn write(root: &Root, relative: &str, text: &str) {
    let path = root.0.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub fn script(root: &Root, name: &str, body: &str) {
    let path = root.0.join("bin").join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Every path under `dir` with its kind and size, sorted.
pub fn inventory(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let meta = fs::symlink_metadata(entry.path()).unwrap();
            out.push(format!(
                "{} {} {}",
                entry.path().display(),
                meta.len(),
                meta.is_dir()
            ));
            if meta.is_dir() {
                walk(&entry.path(), out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

pub fn result_of(ran: &Ran) -> String {
    assert_eq!(ran.exit, 0, "{} {}", ran.stdout, ran.stderr);
    assert_eq!(ran.stderr, "");
    ran.stdout.clone()
}
