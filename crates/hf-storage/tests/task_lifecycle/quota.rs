//! Private quota rows share the capture transaction and its exact lifecycle binding.
use super::support::*;
use crate::fixture_support::{A, B, later, world};
use hf_application::{
    owner_runtime::DigestPort,
    quota_capture::{QuotaCaptureAdmission, QuotaCaptureFact, QuotaCaptureRequest, source_binding},
    task_lifecycle::CaptureAdmissionRefused,
};
use hf_domain::{
    capture::FileIdentity,
    stream_observation::{DiagnosticSource, FailureDiagnostic},
    task_lifecycle::{ExecutionObservation, LifecycleDelta},
};
use hf_storage::LifecycleEventPublication;

pub(super) struct QuotaGate {
    pub(super) fact: QuotaCaptureFact,
    pub(super) refuse: bool,
}
impl QuotaCaptureAdmission for QuotaGate {
    fn fact(&self) -> &QuotaCaptureFact {
        &self.fact
    }
    fn admit(&self, request: &QuotaCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        if self.refuse || request.fact != &self.fact {
            Err(CaptureAdmissionRefused)
        } else {
            Ok(())
        }
    }
}
pub(super) fn fact(
    binding: &hf_domain::task_lifecycle::LifecycleBinding,
    stderr: bool,
) -> QuotaCaptureFact {
    let stdout_source = FileIdentity {
        device: 1,
        inode: 2,
    };
    let stderr_source = FileIdentity {
        device: 1,
        inode: 3,
    };
    let sha = hf_storage::Sha256Digest;
    let source_binding = source_binding(&sha, binding, &stdout_source, &stderr_source);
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
        start: 2,
        end: 9,
        digest: sha.digest_parts(&[b"quota!\n"]),
        stdout_source,
        stderr_source,
        source_binding,
    }
}

#[test]
fn quota_rejects_non_capture_delta_and_nonadvancing_channel() {
    let w = world();
    let task = crate::task_writer_support::running(A);
    let req = request(&w.store, 71);
    let initial = w
        .store
        .prepare_lifecycle(&req, &task, &ACCEPT, later(5))
        .unwrap();
    let child = claim_child(&w, &initial.binding);
    let fence = child.ownership.fence().unwrap();
    let gate = QuotaGate {
        fact: fact(&initial.binding, false),
        refuse: false,
    };
    let capture = CaptureGate::new(false);
    let publication = LifecycleEventPublication {
        session: None,
        events: &[],
        capture: &capture,
        quota: Some(&gate),
    };
    assert!(
        w.store
            .read_private_quota_capture(&initial.binding, later(5))
            .unwrap()
            .is_none()
    );

    // A proof cannot authorize a non-capture delta or a non-advancing channel.
    assert!(
        w.store
            .apply_lifecycle_events(
                &initial.binding,
                Some(&fence),
                child.revision,
                &LifecycleDelta::OwnerClaimed(owner(51)),
                &publication,
                later(5)
            )
            .is_err()
    );
    assert!(
        w.store
            .apply_lifecycle_events(
                &initial.binding,
                Some(&fence),
                child.revision,
                &LifecycleDelta::ObservationCommitted(ExecutionObservation::default()),
                &publication,
                later(5)
            )
            .is_err()
    );
    assert_eq!(
        w.store
            .read_lifecycle(&initial.binding, later(5))
            .unwrap()
            .unwrap()
            .revision,
        child.revision
    );
}

#[test]
fn quota_row_commits_with_capture_and_rejects_replay_or_another_delta() {
    let w = world();
    let task = crate::task_writer_support::running(A);
    let req = request(&w.store, 71);
    let initial = w
        .store
        .prepare_lifecycle(&req, &task, &ACCEPT, later(5))
        .unwrap();
    let child = claim_child(&w, &initial.binding);
    let fence = child.ownership.fence().unwrap();
    let gate = QuotaGate {
        fact: fact(&initial.binding, false),
        refuse: false,
    };
    let capture = CaptureGate::new(false);
    let publication = LifecycleEventPublication {
        session: None,
        events: &[],
        capture: &capture,
        quota: Some(&gate),
    };
    let observation = ExecutionObservation {
        stdout_end: 9,
        ..ExecutionObservation::default()
    };
    let accepted = w
        .store
        .apply_lifecycle_events(
            &initial.binding,
            Some(&fence),
            child.revision,
            &LifecycleDelta::ObservationCommitted(observation),
            &publication,
            later(5),
        )
        .unwrap();
    assert_eq!(
        w.store
            .read_private_quota_capture(&initial.binding, later(5))
            .unwrap(),
        Some(gate.fact.clone())
    );
    // A later capture cannot reinsert the point-keyed fact.
    let next = ExecutionObservation {
        stdout_end: 10,
        ..ExecutionObservation::default()
    };
    assert!(
        w.store
            .apply_lifecycle_events(
                &initial.binding,
                Some(&fence),
                accepted.revision,
                &LifecycleDelta::ObservationCommitted(next),
                &publication,
                later(5)
            )
            .is_err()
    );
    assert_eq!(
        w.store
            .read_lifecycle(&initial.binding, later(5))
            .unwrap()
            .unwrap()
            .revision,
        accepted.revision
    );
    assert_eq!(
        w.store
            .read_private_quota_capture(&initial.binding, later(5))
            .unwrap(),
        Some(gate.fact)
    );
}

#[test]
fn quota_refusal_and_late_sql_failure_roll_back_capture_and_private_row() {
    for refuse in [true, false] {
        let w = world();
        let task = crate::task_writer_support::running(B);
        let req = request(&w.store, 81);
        let initial = w
            .store
            .prepare_lifecycle(&req, &task, &ACCEPT, later(5))
            .unwrap();
        let child = claim_child(&w, &initial.binding);
        let fence = child.ownership.fence().unwrap();
        let gate = QuotaGate {
            fact: fact(&initial.binding, true),
            refuse,
        };
        let capture = CaptureGate::new(false);
        let publication = LifecycleEventPublication {
            session: None,
            events: &[],
            capture: &capture,
            quota: Some(&gate),
        };
        if !refuse {
            w.raw().execute_batch("CREATE TRIGGER reject_quota_lifecycle_update BEFORE UPDATE ON lifecycle_records BEGIN SELECT RAISE(ABORT, 'injected late failure'); END;").unwrap();
        }
        let observation = ExecutionObservation {
            stderr_end: 9,
            ..ExecutionObservation::default()
        };
        assert!(
            w.store
                .apply_lifecycle_events(
                    &initial.binding,
                    Some(&fence),
                    child.revision,
                    &LifecycleDelta::ObservationCommitted(observation),
                    &publication,
                    later(5)
                )
                .is_err()
        );
        let after = w
            .store
            .read_lifecycle(&initial.binding, later(5))
            .unwrap()
            .unwrap();
        assert_eq!(after.revision, child.revision);
        assert_eq!(after.observation.stderr_end, 0);
        assert!(
            w.store
                .read_private_quota_capture(&initial.binding, later(5))
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn quota_fact_rejects_invalid_ranges_sources_and_wrong_binding() {
    let w = world();
    let task = crate::task_writer_support::running(A);
    let req = request(&w.store, 91);
    let initial = w
        .store
        .prepare_lifecycle(&req, &task, &ACCEPT, later(5))
        .unwrap();
    let child = claim_child(&w, &initial.binding);
    let fence = child.ownership.fence().unwrap();
    let valid = fact(&initial.binding, true);
    for bad in 0..5 {
        let mut candidate = valid.clone();
        match bad {
            0 => candidate.end = candidate.start,
            1 => candidate.end = 2 + 64 * 1024 + 2,
            2 => candidate.source_binding = hf_storage::Sha256Digest.digest_parts(&[b"foreign"]),
            3 => candidate.stderr_source.inode += 1,
            _ => candidate.diagnostic.source = DiagnosticSource::Stream("stream:unsupported"),
        }
        let gate = QuotaGate {
            fact: candidate,
            refuse: false,
        };
        let capture = CaptureGate::new(false);
        let publication = LifecycleEventPublication {
            session: None,
            events: &[],
            capture: &capture,
            quota: Some(&gate),
        };
        let observation = ExecutionObservation {
            stderr_end: 9,
            ..ExecutionObservation::default()
        };
        assert!(
            w.store
                .apply_lifecycle_events(
                    &initial.binding,
                    Some(&fence),
                    child.revision,
                    &LifecycleDelta::ObservationCommitted(observation),
                    &publication,
                    later(5)
                )
                .is_err()
        );
        assert!(
            w.store
                .read_private_quota_capture(&initial.binding, later(5))
                .unwrap()
                .is_none()
        );
    }
    let mut bound = valid;
    bound.end = bound.start + 64 * 1024 + 1;
    assert!(bound.valid());
    bound.end += 1;
    assert!(!bound.valid());
    bound.diagnostic.source = DiagnosticSource::Stream("stream:error");
    bound.end = bound.start + 1024 * 1024 + 1;
    assert!(bound.valid());
    bound.end += 1;
    assert!(!bound.valid());
}
