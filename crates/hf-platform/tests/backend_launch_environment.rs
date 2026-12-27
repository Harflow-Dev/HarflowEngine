#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! PATH discovery accepts the shared environment entry bound and refuses one entry more.
use hf_application::{
    prepared_launch::{StreamDigestPort, StreamingDigestFactory},
    recovery::RecoveryError,
};
use hf_domain::{
    environment::MAX_ENVIRONMENT_ENTRIES, ownership::Digest, task_launch::LaunchRefusal,
};
use hf_platform::backend_launch::{BackendProgram, observe_selection};
use std::{
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "hf-backend-env-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let claude = path.join("claude");
        fs::write(&claude, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o700)).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Stream;
impl StreamDigestPort for Stream {
    fn update(&mut self, _: &[u8]) -> Result<(), RecoveryError> {
        Ok(())
    }
    fn finish(self) -> Result<Digest, RecoveryError> {
        Digest::new("a".repeat(64)).map_err(|_| RecoveryError::Invalid)
    }
}
struct Factory;
impl StreamingDigestFactory for Factory {
    type Stream = Stream;
    fn start(&self, _: usize) -> Result<Stream, RecoveryError> {
        Ok(Stream)
    }
}

fn environment(scratch: &Scratch, count: usize) -> Vec<(OsString, OsString)> {
    let mut values = vec![("PATH".into(), scratch.0.as_os_str().to_owned())];
    values.extend((1..count).map(|i| (OsString::from(format!("HFX_{i:04}")), OsString::from("x"))));
    assert_eq!(values.len(), count);
    values
}
fn select(values: &[(OsString, OsString)]) -> Result<(), LaunchRefusal> {
    observe_selection(
        BackendProgram::Claude,
        values,
        &Factory,
        Instant::now() + Duration::from_secs(5),
    )
    .map(|_| ())
}

#[test]
fn path_discovery_accepts_the_entry_bound_and_refuses_one_more() {
    let scratch = Scratch::new();
    assert!(select(&environment(&scratch, MAX_ENVIRONMENT_ENTRIES)).is_ok());
    assert!(matches!(
        select(&environment(&scratch, MAX_ENVIRONMENT_ENTRIES + 1)),
        Err(LaunchRefusal::InvalidDiscovery)
    ));
}

#[test]
fn path_discovery_still_requires_exactly_one_bounded_path() {
    let scratch = Scratch::new();
    let mut twice = environment(&scratch, 2);
    twice.push(("PATH".into(), scratch.0.as_os_str().to_owned()));
    assert!(matches!(
        select(&twice),
        Err(LaunchRefusal::InvalidDiscovery)
    ));
    let long = vec![("PATH".into(), OsString::from("/".repeat(16_385)))];
    assert!(matches!(
        select(&long),
        Err(LaunchRefusal::InvalidDiscovery)
    ));
}
