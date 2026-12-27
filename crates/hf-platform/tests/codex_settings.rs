#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use hf_platform::codex_settings::read_codex_config;
use nix::{sys::stat::Mode, unistd::mkfifo};
use std::{
    ffi::{OsStr, OsString},
    fs,
    os::unix::fs::symlink,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("hf-codex-settings-{}-{suffix}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn environment(values: &[(&str, &OsStr)]) -> Vec<(OsString, OsString)> {
    values
        .iter()
        .map(|(key, value)| ((*key).into(), (*value).into()))
        .collect()
}

#[test]
fn settings_use_only_absolute_folders_from_the_child_environment() {
    let scratch = Scratch::new();
    let home_config = scratch.0.join(".codex");
    let codex_config = scratch.0.join("custom");
    fs::create_dir(&home_config).unwrap();
    fs::create_dir(&codex_config).unwrap();
    fs::write(home_config.join("config.toml"), "home").unwrap();
    fs::write(codex_config.join("config.toml"), "codex").unwrap();

    let home = ("HOME", scratch.0.as_os_str());
    let codex = ("CODEX_HOME", codex_config.as_os_str());
    let empty = OsStr::new("");
    // Relative spellings of the two folders that do hold a settings file.
    let depth = std::env::current_dir().unwrap().components().count() - 1;
    let up = PathBuf::from("../".repeat(depth));
    let relative_home = up.join(scratch.0.strip_prefix("/").unwrap());
    let relative_codex = up.join(codex_config.strip_prefix("/").unwrap());
    assert!(relative_codex.join("config.toml").is_file());
    let missing = scratch.0.join("missing");
    type Case<'a> = (&'a [(&'a str, &'a OsStr)], Option<&'a str>);
    let cases: &[Case<'_>] = &[
        (&[home], Some("home")),
        (&[codex], Some("codex")),
        (&[home, codex], Some("codex")),
        (&[home, ("CODEX_HOME", empty)], Some("home")),
        (&[home, ("CODEX_HOME", relative_codex.as_os_str())], None),
        (&[home, ("CODEX_HOME", missing.as_os_str())], None),
        (&[], None),
        (&[("CODEX_HOME", empty)], None),
        (&[("HOME", empty)], None),
        (&[("HOME", relative_home.as_os_str())], None),
        (&[home, home], None),
        (&[codex, codex], None),
        (&[home, codex, home], None),
    ];
    for (values, expected) in cases {
        assert_eq!(
            read_codex_config(&environment(values)).as_deref(),
            *expected,
            "{values:?}"
        );
    }
}

#[test]
fn settings_follow_symlinks_and_require_bounded_regular_utf8_files() {
    let scratch = Scratch::new();
    let config = scratch.0.join("config.toml");
    let env = environment(&[("CODEX_HOME", scratch.0.as_os_str())]);
    let target = scratch.0.join("settings");
    fs::write(&target, b"a\r\nb\rc\n").unwrap();
    symlink(&target, &config).unwrap();
    assert_eq!(read_codex_config(&env).as_deref(), Some("a\nb\nc\n"));

    let limit = 1024 * 1024;
    let at_limit = "x".repeat(limit);
    fs::write(&target, &at_limit).unwrap();
    assert_eq!(read_codex_config(&env), Some(at_limit));
    fs::write(&target, vec![b'x'; limit + 1]).unwrap();
    assert_eq!(read_codex_config(&env), None);
    fs::write(&target, [0xff]).unwrap();
    assert_eq!(read_codex_config(&env), None);
    fs::remove_file(&config).unwrap();
    fs::create_dir(&config).unwrap();
    assert_eq!(read_codex_config(&env), None);
}

#[test]
fn settings_refuse_a_fifo_without_waiting_for_a_writer() {
    let scratch = Scratch::new();
    mkfifo(
        &scratch.0.join("config.toml"),
        Mode::S_IRUSR | Mode::S_IWUSR,
    )
    .unwrap();
    let env = environment(&[("CODEX_HOME", scratch.0.as_os_str())]);
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ = send.send(read_codex_config(&env));
    });
    let result = receive.recv_timeout(Duration::from_secs(2));
    if result.is_ok() {
        worker.join().unwrap();
    }
    assert_eq!(result, Ok(None));
}
