//! Private quota rows remain readable across writer interruption and reject damaged data.
use super::{
    quota::{QuotaGate, fact},
    support::*,
};
use crate::fixture_support::{A, B, later, world};
use hf_domain::task_lifecycle::{ExecutionObservation, LifecycleDelta};
use hf_storage::LifecycleEventPublication;

#[test]
fn committed_quota_remains_readable_after_lost_ack_and_writer_close() {
    let w = world();
    let task = crate::task_writer_support::running(A);
    let req = request(&w.store, 101);
    let initial = w
        .store
        .prepare_lifecycle(&req, &task, &ACCEPT, later(5))
        .unwrap();
    let child = claim_child(&w, &initial.binding);
    let fence = child.ownership.fence().unwrap();
    let gate = QuotaGate {
        fact: fact(&initial.binding, true),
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
    let mut wrong_fence = fence.clone();
    wrong_fence.attempt = id(250);
    assert!(
        w.store
            .apply_lifecycle_events(
                &initial.binding,
                Some(&wrong_fence),
                child.revision,
                &LifecycleDelta::ObservationCommitted(observation.clone()),
                &publication,
                later(5)
            )
            .is_err()
    );
    // Discard the successful result as if the writer lost the acknowledgement.
    drop(
        w.store
            .apply_lifecycle_events(
                &initial.binding,
                Some(&fence),
                child.revision,
                &LifecycleDelta::ObservationCommitted(observation),
                &publication,
                later(5),
            )
            .unwrap(),
    );
    let root = w.root.clone();
    let expected = gate.fact.clone();
    drop(w.store);
    let reopened = hf_storage::Store::open(
        &root,
        crate::common::default_limits(),
        later(5),
        crate::common::lease::lease_port(),
    )
    .unwrap();
    assert_eq!(
        reopened
            .read_private_quota_capture(&initial.binding, later(5))
            .unwrap(),
        Some(expected)
    );
    let mut wrong_attempt = initial.binding.clone();
    wrong_attempt.attempt = id(249);
    assert!(
        reopened
            .read_private_quota_capture(&wrong_attempt, later(5))
            .is_err()
    );
}

#[test]
fn malformed_private_quota_rows_are_refused_on_read() {
    let w = world();
    let task = crate::task_writer_support::running(B);
    let req = request(&w.store, 111);
    let initial = w
        .store
        .prepare_lifecycle(&req, &task, &ACCEPT, later(5))
        .unwrap();
    let child = claim_child(&w, &initial.binding);
    let fence = child.ownership.fence().unwrap();
    let gate = QuotaGate {
        fact: fact(&initial.binding, true),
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
    w.store
        .apply_lifecycle_events(
            &initial.binding,
            Some(&fence),
            child.revision,
            &LifecycleDelta::ObservationCommitted(observation),
            &publication,
            later(5),
        )
        .unwrap();
    let db = w.raw();
    for change in [
        "source_binding=printf('%064d',0)",
        "reason='invalid'",
        "reset_kind='number',reset_value='NaN'",
        "end=10",
        "attempt='ffffffffffffffffffffffffffffffff'",
    ] {
        db.execute_batch("SAVEPOINT damage").unwrap();
        db.execute_batch(&format!("UPDATE private_quota_captures SET {change}"))
            .unwrap();
        // Another connection cannot see an uncommitted savepoint.
        db.execute_batch("RELEASE damage").unwrap();
        assert!(
            w.store
                .read_private_quota_capture(&initial.binding, later(5))
                .is_err(),
            "{change}"
        );
        db.execute_batch("DELETE FROM private_quota_captures")
            .unwrap();
        // Restore the original row from the valid capture fixture for the next case.
        db.execute("INSERT INTO private_quota_captures VALUES (?1,?2,?3,?4,14,'usage_limit',?5,'stderr',NULL,NULL,2,9,?6,?7,?8,?9,?10,?11)",
            rusqlite::params![initial.binding.task.as_str(), initial.binding.operation.as_str(), initial.binding.attempt.as_str(),
                initial.binding.generation.as_str(), hf_domain::usage_limit::USAGE_LIMIT_REASON, gate.fact.digest.as_str(),
                gate.fact.stdout_source.device.to_be_bytes().as_slice(), gate.fact.stdout_source.inode.to_be_bytes().as_slice(),
                gate.fact.stderr_source.device.to_be_bytes().as_slice(), gate.fact.stderr_source.inode.to_be_bytes().as_slice(),
                gate.fact.source_binding.as_str()]).unwrap();
        assert_eq!(
            w.store
                .read_private_quota_capture(&initial.binding, later(5))
                .unwrap(),
            Some(gate.fact.clone())
        );
    }
}

#[test]
fn private_quota_text_reset_round_trips() {
    let w = world();
    let task = crate::task_writer_support::running(A);
    let req = request(&w.store, 131);
    let initial = w
        .store
        .prepare_lifecycle(&req, &task, &ACCEPT, later(5))
        .unwrap();
    let child = claim_child(&w, &initial.binding);
    let mut candidate = fact(&initial.binding, false);
    candidate.diagnostic.reset_at = Some(hf_domain::stream_observation::ResetAt::Text(
        "2026-12-14T10:00:00+07:00".into(),
    ));
    let gate = QuotaGate {
        fact: candidate.clone(),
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
    w.store
        .apply_lifecycle_events(
            &initial.binding,
            Some(&child.ownership.fence().unwrap()),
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
        Some(candidate)
    );
}

#[test]
fn turn_failed_quota_round_trips_at_stdout_extent_limit() {
    const MAX_EXTENT: u64 = 1_048_577;
    for extent in [MAX_EXTENT + 1, MAX_EXTENT] {
        let w = world();
        let initial = w
            .store
            .prepare_lifecycle(
                &request(&w.store, 125),
                &crate::task_writer_support::running(A),
                &ACCEPT,
                later(5),
            )
            .unwrap();
        let child = claim_child(&w, &initial.binding);
        let mut fact = fact(&initial.binding, false);
        fact.diagnostic.source =
            hf_domain::stream_observation::DiagnosticSource::Stream("stream:turn.failed");
        fact.end = fact.start + extent;
        let gate = QuotaGate {
            fact,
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
            stdout_end: gate.fact.end,
            ..ExecutionObservation::default()
        };
        let result = w.store.apply_lifecycle_events(
            &initial.binding,
            child.ownership.fence().as_ref(),
            child.revision,
            &LifecycleDelta::ObservationCommitted(observation),
            &publication,
            later(5),
        );
        let read = w
            .store
            .read_private_quota_capture(&initial.binding, later(5))
            .unwrap();
        if extent == MAX_EXTENT {
            result.unwrap();
            assert_eq!(read, Some(gate.fact));
        } else {
            assert!(matches!(result, Err(hf_storage::Error::InvalidOwnership)));
            assert_eq!(read, None);
            assert_eq!(
                w.store.read_lifecycle(&initial.binding, later(5)).unwrap(),
                Some(child)
            );
        }
    }
}
