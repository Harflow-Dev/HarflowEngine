#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use hf_application::{
    prepared_launch::{StreamDigestPort, StreamingDigestFactory},
    recovery::RecoveryError,
    task_launch::BackendDiscoveryPort,
};
use hf_domain::{ownership::Digest, process::ProcessExit, task_launch::LaunchRefusal};
use hf_platform::{
    backend_launch::{BackendProgram, PathBackendDiscovery, observe_selection},
    process::{MacIdentity, OwnedSignal, WaitOutcome},
};
use std::{
    ffi::OsString,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

static SPAWN: Mutex<()> = Mutex::new(());

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "hf-backend-program-{}-{suffix}",
                std::process::id()
            ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct DigestStream(u64);
impl StreamDigestPort for DigestStream {
    fn update(&mut self, bytes: &[u8]) -> Result<(), RecoveryError> {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
        Ok(())
    }
    fn finish(self) -> Result<Digest, RecoveryError> {
        Digest::new(format!("{:064x}", self.0)).map_err(|_| RecoveryError::Invalid)
    }
}
struct DigestFactory;
impl StreamingDigestFactory for DigestFactory {
    type Stream = DigestStream;
    fn start(&self, _: usize) -> Result<Self::Stream, RecoveryError> {
        Ok(DigestStream(0xcbf29ce484222325))
    }
}

fn executable(path: &Path, contents: &[u8]) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn environment(folder: &Path) -> Vec<(OsString, OsString)> {
    vec![("PATH".into(), folder.into())]
}

fn settle_pending(discovery: &mut PathBackendDiscovery<DigestFactory>) -> bool {
    let Some(mut child) = discovery.take_pending_probe() else {
        return false;
    };
    if !matches!(
        child.try_wait(),
        Ok(ProcessExit::Code(_) | ProcessExit::Signal(_))
    ) {
        if let Some(identity) = child.registered_identity().cloned() {
            let _ = child.request_signal(&identity, &MacIdentity, OwnedSignal::Kill, deadline());
        }
        if !matches!(
            child.wait_until(deadline(), || false),
            Ok(WaitOutcome::Exited(_))
        ) {
            eprintln!("version probe could not be reaped");
            std::process::abort();
        }
    }
    true
}

#[test]
fn selects_each_named_program_and_keeps_symlink_paths() {
    let _guard = SPAWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = Scratch::new();
    let physical = scratch.0.join("codex-real");
    executable(&physical, b"#!/bin/sh\n[ \"$1\" = --version ] || exit 1\nprintf 'codex-cli 0.179.0\\n'\nprintf warning >&2\n");
    symlink(&physical, scratch.0.join("codex")).unwrap();
    executable(
        &scratch.0.join("claude"),
        b"#!/bin/sh\nprintf '2.1.322 (Claude Code)\\n'\n",
    );

    for (program, name, version, target) in [
        (BackendProgram::Codex, "codex", "0.179.0", physical),
        (
            BackendProgram::Claude,
            "claude",
            "2.1.322",
            scratch.0.join("claude"),
        ),
    ] {
        let mut discovery =
            PathBackendDiscovery::new(program, DigestFactory, environment(&scratch.0));
        let result = discovery.discover(deadline());
        assert!(!settle_pending(&mut discovery));
        let found = result.unwrap();
        assert_eq!(found.version, version);
        assert_eq!(Path::new(&found.binary.logical_path), scratch.0.join(name));
        assert_eq!(
            Path::new(&found.binary.physical_path),
            target.canonicalize().unwrap()
        );
        assert!(discovery.settled_probe().is_some());
    }
}

#[test]
fn codex_requires_a_strict_version_line() {
    check_probe(
        BackendProgram::Codex,
        "printf 'codex-cli 1234567890123456789012345678.1.2\\n'",
        Ok("1234567890123456789012345678.1.2"),
    );
    for line in [
        "0.179.0\n",
        "codex-cli 0.179.0",
        "codex-cli 0.179.0\r\n",
        "codex-cli 0.179.0.1\n",
        "codex-cli 0.a.0\n",
        "codex-cli 0.162.0-alpha.17.2\n",
        "codex-cli 12345678901234567890123456789.1.2\n",
        "codex-cli 0.179.0 \n",
        "codex-cli 0.179.0\nextra\n",
    ] {
        check_probe(
            BackendProgram::Codex,
            &format!("printf '%s' '{line}'"),
            Err(LaunchRefusal::UnsupportedVersion),
        );
    }
}

fn check_probe(program: BackendProgram, body: &str, expected: Result<&str, LaunchRefusal>) {
    let _guard = SPAWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = Scratch::new();
    let name = match program {
        BackendProgram::Codex => "codex",
        BackendProgram::Claude => "claude",
    };
    executable(
        &scratch.0.join(name),
        format!("#!/bin/sh\n{body}\n").as_bytes(),
    );
    let mut discovery = PathBackendDiscovery::new(program, DigestFactory, environment(&scratch.0));
    let result = discovery.discover(deadline()).map(|found| found.version);
    let pending = settle_pending(&mut discovery);
    assert_eq!(
        result.as_deref().map_err(|error| *error),
        expected,
        "{body:.100}"
    );
    let unsettled = expected == Err(LaunchRefusal::ProbeUnsettled);
    assert_eq!(pending, unsettled, "{body:.100}");
    assert_eq!(discovery.settled_probe().is_some(), !unsettled);
}

#[test]
fn probe_requires_success_and_claude_requires_empty_stderr() {
    use LaunchRefusal::Unavailable;
    check_probe(
        BackendProgram::Claude,
        "printf '2.1.322 (Claude Code)\\n'; printf warning >&2",
        Err(Unavailable),
    );
    check_probe(
        BackendProgram::Codex,
        "printf 'codex-cli 0.179.0\\n'; exit 1",
        Err(Unavailable),
    );
}

#[test]
fn stdout_capture_is_bounded_before_version_parsing() {
    for (size, refusal) in [
        (4096, LaunchRefusal::UnsupportedVersion),
        (4097, LaunchRefusal::ProbeUnsettled),
    ] {
        let bytes = "x".repeat(size);
        check_probe(
            BackendProgram::Codex,
            &format!("printf '%s' '{bytes}'"),
            Err(refusal),
        );
    }
}

#[test]
fn codex_stderr_warning_must_fit_the_capture_limit() {
    for (size, expected) in [
        (4096, Ok("0.179.0")),
        (4097, Err(LaunchRefusal::ProbeUnsettled)),
    ] {
        let bytes = "x".repeat(size);
        check_probe(
            BackendProgram::Codex,
            &format!("printf 'codex-cli 0.179.0\\n'; printf '%s' '{bytes}' >&2"),
            expected,
        );
    }
}

#[test]
fn stalled_probe_retains_its_child() {
    let _guard = SPAWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let scratch = Scratch::new();
    executable(&scratch.0.join("codex"), b"#!/bin/sh\nexec /bin/sleep 20\n");
    let mut discovery = PathBackendDiscovery::new(
        BackendProgram::Codex,
        DigestFactory,
        environment(&scratch.0),
    );
    let result = discovery.discover(Instant::now() + Duration::from_secs(5));
    let settled = discovery.settled_probe().is_some();
    let pending = settle_pending(&mut discovery);
    assert_eq!(result, Err(LaunchRefusal::ProbeUnsettled));
    assert!(pending);
    assert!(!settled);
}

#[test]
fn replacing_the_pinned_program_refuses_discovery() {
    let scratch = Scratch::new();
    let path = scratch.0.join("codex");
    let replacement = scratch.0.join("replacement");
    executable(&path, b"#!/bin/sh\nprintf 'codex-cli 0.179.0\\n'\n");
    executable(&replacement, b"#!/bin/sh\nprintf 'codex-cli 0.180.0\\n'\n");
    let env = environment(&scratch.0);
    let pin = observe_selection(BackendProgram::Codex, &env, &DigestFactory, deadline()).unwrap();
    fs::rename(replacement, path).unwrap();
    let _guard = SPAWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut discovery =
        PathBackendDiscovery::new_pinned(BackendProgram::Codex, DigestFactory, env, pin);
    let result = discovery.discover(deadline());
    assert!(!settle_pending(&mut discovery));
    assert_eq!(result, Err(LaunchRefusal::IdentityChanged));
    assert!(discovery.settled_probe().is_none());
}
