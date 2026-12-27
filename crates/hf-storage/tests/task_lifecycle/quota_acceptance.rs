//! A recorded acceptance must bind the same original capture sources.
use super::{
    quota::{QuotaGate, fact},
    support::*,
};
use crate::fixture_support::{A, later, world};
use hf_application::{
    quota_capture::source_binding,
    task_runtime::{AcceptanceAdmission, InvalidIntent},
};
use hf_domain::{
    task_lifecycle::ExecutionObservation, task_lifecycle::LifecycleDelta,
    task_runtime::AcceptanceReadiness,
};
use hf_storage::LifecycleEventPublication;

struct AcceptanceGate;
impl AcceptanceAdmission for AcceptanceGate {
    fn admit(
        &self,
        evidence: &hf_domain::task_lifecycle::LifecycleEvidence,
        readiness: &AcceptanceReadiness,
    ) -> Result<(), InvalidIntent> {
        if evidence.ownership.child.as_ref() == Some(&readiness.child) {
            Ok(())
        } else {
            Err(InvalidIntent)
        }
    }
}

#[test]
fn accepted_source_must_match_private_quota_source() {
    for matches in [true, false] {
        let w = world();
        let task = crate::task_writer_support::running(A);
        let req = request(&w.store, 121);
        let initial = w
            .store
            .prepare_lifecycle(&req, &task, &ACCEPT, later(5))
            .unwrap();
        let spawned = claim_child(&w, &initial.binding);
        let gate = QuotaGate {
            fact: fact(&initial.binding, false),
            refuse: false,
        };
        let mut accepted_stdout = gate.fact.stdout_source.clone();
        if !matches {
            accepted_stdout.inode += 1;
        }
        let accepted_binding = source_binding(
            &hf_storage::Sha256Digest,
            &initial.binding,
            &accepted_stdout,
            &gate.fact.stderr_source,
        );
        let readiness = AcceptanceReadiness {
            child: spawned.ownership.child.clone().unwrap(),
            control_endpoint: "/tmp/hf-owner/control.sock".into(),
            source_binding: accepted_binding,
        };
        let accepted = w
            .store
            .record_launch_acceptance(
                &initial.binding,
                &spawned.ownership.fence().unwrap(),
                spawned.revision,
                &readiness,
                &AcceptanceGate,
                later(5),
            )
            .unwrap();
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
        let result = w.store.apply_lifecycle_events(
            &initial.binding,
            Some(&accepted.ownership.fence().unwrap()),
            accepted.revision,
            &LifecycleDelta::ObservationCommitted(observation),
            &publication,
            later(5),
        );
        assert_eq!(result.is_ok(), matches);
        let stored = w
            .store
            .read_private_quota_capture(&initial.binding, later(5))
            .unwrap();
        assert_eq!(stored, matches.then_some(gate.fact.clone()));
        let after = w
            .store
            .read_lifecycle(&initial.binding, later(5))
            .unwrap()
            .unwrap();
        assert_eq!(after.revision, accepted.revision + u64::from(matches));
        assert_eq!(after.observation.stdout_end, if matches { 9 } else { 0 });
    }
}
