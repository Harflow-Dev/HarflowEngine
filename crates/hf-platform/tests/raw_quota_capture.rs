#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Verify bounded quota ranges through the retained original raw descriptors.
use hf_application::{
    digest::DigestPort,
    quota_capture::{QuotaCaptureAdmission, QuotaCaptureFact, QuotaCaptureRequest, source_binding},
    task_lifecycle::{CaptureProgress, DurableCaptureRequest},
};
use hf_domain::{
    ownership::{Digest, Id},
    process::ProcessIdentity,
    stream_observation::{DiagnosticSource, FailureDiagnostic},
    task_lifecycle::LifecycleBinding,
    task_read::TaskId,
};
use hf_platform::task_runtime::raw::{RawCapture, RawRootHold};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    time::{Duration, Instant},
};

// A deterministic test port makes the exact bytes read by the platform observable.
// The host and storage integration cases use the production SHA-256 adapter.
// Raw capture preparation shares the process-wide lease state.
static LEASE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn case_guard() -> std::sync::MutexGuard<'static, ()> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match LEASE_TEST_LOCK.try_lock() {
            Ok(guard) => return guard,
            Err(std::sync::TryLockError::Poisoned(error)) => return error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::yield_now();
            }
            Err(std::sync::TryLockError::WouldBlock) => panic!("test case admission deadline"),
        }
    }
}

struct TestDigest;
impl DigestPort for TestDigest {
    fn digest_parts(&self, parts: &[&[u8]]) -> Digest {
        let mut result = [0; 32];
        for i in 0..4 {
            let mut hash = DefaultHasher::new();
            i.hash(&mut hash);
            for part in parts {
                hash.write(part);
            }
            result[i * 8..(i + 1) * 8].copy_from_slice(&hash.finish().to_be_bytes());
        }
        Digest::from_sha256_bytes(result)
    }
}
struct Hold;
impl RawRootHold for Hold {
    fn validate(&self, _: &LifecycleBinding) -> std::io::Result<()> {
        Ok(())
    }
}
struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let path = base.join(format!("hf-quota-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}
fn binding() -> LifecycleBinding {
    let id = |c: char| Id::new(c.to_string().repeat(32)).unwrap();
    LifecycleBinding {
        task: TaskId::new("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into()).unwrap(),
        operation: id('1'),
        attempt: id('2'),
        generation: id('3'),
    }
}
fn child(pid: u32) -> ProcessIdentity {
    ProcessIdentity::new(
        pid,
        1_768_000_010,
        7200,
        "01234567-89ab-cdef-0123-456789abcdef".into(),
    )
    .unwrap()
}
fn capture(scratch: &Scratch) -> RawCapture {
    RawCapture::prepare(&scratch.0, Box::new(Hold), binding(), deadline())
        .unwrap()
        .bind(child(7200))
}
fn fact(raw: &RawCapture, stderr: bool, start: u64, line: &[u8]) -> QuotaCaptureFact {
    let (stdout_source, stderr_source) = raw.source_identities();
    QuotaCaptureFact {
        diagnostic: FailureDiagnostic {
            category: "usage_limit",
            reason: hf_domain::usage_limit::USAGE_LIMIT_REASON,
            source: if stderr {
                DiagnosticSource::Stderr
            } else {
                DiagnosticSource::Stream("stream:rate_limit_event")
            },
            reset_at: None,
        },
        start,
        end: start + line.len() as u64,
        digest: TestDigest.digest_parts(&[line]),
        source_binding: source_binding(&TestDigest, &binding(), &stdout_source, &stderr_source),
        stdout_source,
        stderr_source,
    }
}

#[test]
fn split_binary_line_proof_binds_child_binding_endpoints_and_exact_fact() {
    let _serial = case_guard();
    for stderr in [false, true] {
        let scratch = Scratch::new(if stderr { "stderr" } else { "stdout" });
        let mut raw = capture(&scratch);
        let line = b"quota \xff\n";
        let first = raw
            .append(
                if stderr { b"" } else { &line[..3] },
                if stderr { &line[..3] } else { b"" },
                deadline(),
            )
            .unwrap();
        raw.acknowledge(&first).unwrap();
        let view = raw
            .append(
                if stderr { b"" } else { &line[3..] },
                if stderr { &line[3..] } else { b"" },
                deadline(),
            )
            .unwrap();
        let candidate = fact(&raw, stderr, 0, line);
        let proof = raw
            .verify_quota_capture(&view, &candidate, &TestDigest, deadline())
            .unwrap();
        let before = CaptureProgress {
            stdout_end: if stderr { 0 } else { 3 },
            stderr_end: if stderr { 3 } else { 0 },
            known_loss: false,
        };
        let after = CaptureProgress {
            stdout_end: if stderr { 0 } else { line.len() as u64 },
            stderr_end: if stderr { line.len() as u64 } else { 0 },
            known_loss: false,
        };
        let binding = binding();
        let child = child(7200);
        let request = || QuotaCaptureRequest {
            capture: DurableCaptureRequest {
                binding: &binding,
                child: &child,
                previous: before,
                next: after,
            },
            fact: &candidate,
        };
        assert!(proof.admit(&request()).is_ok());
        let mut changed = candidate.clone();
        changed.digest = TestDigest.digest_parts(&[b"different"]);
        let mut wrong = request();
        wrong.fact = &changed;
        assert!(proof.admit(&wrong).is_err());
        let other_child = self::child(7201);
        let mut wrong = request();
        wrong.capture.child = &other_child;
        assert!(proof.admit(&wrong).is_err());
        let mut wrong = request();
        wrong.capture.previous.stdout_end += 1;
        assert!(proof.admit(&wrong).is_err());
        let mut wrong = request();
        wrong.capture.next.stderr_end += 1;
        assert!(proof.admit(&wrong).is_err());
        let mut other_binding = binding.clone();
        other_binding.attempt = Id::new("4".repeat(32)).unwrap();
        let mut wrong = request();
        wrong.capture.binding = &other_binding;
        assert!(proof.admit(&wrong).is_err());
    }
}

#[test]
fn invalid_or_mutated_extent_poison_capture_before_publication() {
    let _serial = case_guard();
    for case in [
        "digest",
        "source",
        "binding",
        "range",
        "overwrite",
        "replace",
        "deadline",
    ] {
        let scratch = Scratch::new(case);
        let mut raw = capture(&scratch);
        let line = b"quota\n";
        let first = raw.append(&line[..2], b"", deadline()).unwrap();
        raw.acknowledge(&first).unwrap();
        let view = raw.append(&line[2..], b"", deadline()).unwrap();
        let mut candidate = fact(&raw, false, 0, line);
        let path = scratch
            .0
            .join("private-payload")
            .join(binding().generation.as_str())
            .join(binding().task.as_str())
            .join(binding().attempt.as_str())
            .join("stdout.raw");
        match case {
            "digest" => candidate.digest = TestDigest.digest_parts(&[b"other"]),
            "source" => candidate.stdout_source.inode += 1,
            "binding" => candidate.source_binding = TestDigest.digest_parts(&[b"other"]),
            "range" => candidate.end += 1,
            "overwrite" => fs::write(&path, b"X uota\n")
                .and_then(|_| fs::write(&path, b"Xqu ta\n"))
                .unwrap(),
            "replace" => {
                fs::rename(&path, path.with_extension("old")).unwrap();
                fs::write(&path, line).unwrap();
            }
            _ => {}
        }
        // Preserve length for the overwrite case so identity and length alone cannot detect it.
        if case == "overwrite" {
            fs::write(&path, b"Xuata\n").unwrap();
        }
        let until = if case == "deadline" {
            Instant::now() - Duration::from_secs(1)
        } else {
            deadline()
        };
        assert!(
            raw.verify_quota_capture(&view, &candidate, &TestDigest, until)
                .is_err(),
            "{case}"
        );
        assert!(raw.is_poisoned(), "{case}");
        assert!(raw.view(deadline()).is_err(), "{case}");
    }
}
