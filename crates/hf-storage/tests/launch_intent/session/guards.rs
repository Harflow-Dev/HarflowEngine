use super::*;
use hf_application::{
    quota_capture::{QuotaCaptureAdmission, QuotaCaptureFact, QuotaCaptureRequest, source_binding},
    task_lifecycle::InitialProjectionValidator,
    task_runtime::PreAgentRefusalAdmission,
};
use hf_domain::{
    capture::FileIdentity,
    stream_observation::{DiagnosticSource, FailureDiagnostic},
};

impl InitialProjectionValidator for Gate {
    fn validate(
        &self,
        _: &InitialProjectionFacts<'_>,
        _: &[u8],
        _: &[u8],
    ) -> Result<(), InvalidInitialProjection> {
        Ok(())
    }
}
impl PreAgentRefusalAdmission for Gate {
    fn admit(
        &self,
        _: &LifecycleEvidence,
        _: &str,
    ) -> Result<(), hf_application::task_runtime::InvalidIntent> {
        Ok(())
    }
}

#[test]
fn childless_and_not_started_launches_refuse_session_publication() {
    let w = world();
    let intent = create(A, "session");
    let initial = w
        .store
        .prepare_launch_intent(
            &request(&w.store, 97),
            &intent,
            &IntentGate {
                refuse: false,
                calls: Default::default(),
            },
            later(5),
        )
        .unwrap();
    let (revision, fence) = claim(&w.store, &initial.binding);
    let mut s = SpawnedTask {
        intent,
        child: child(),
        fence,
        evidence: w
            .store
            .read_lifecycle(&initial.binding, later(5))
            .unwrap()
            .unwrap(),
    };
    assert!(matches!(
        unchanged(&w, || publish(&w, &s, SESSION, 1, 0)),
        Error::OwnershipConflict
    ));
    s.evidence = w
        .store
        .record_launch_not_started(
            &initial.binding,
            Some(&s.fence),
            revision,
            "fixture refused",
            &Gate(true),
            later(5),
        )
        .unwrap();
    assert!(matches!(
        unchanged(&w, || publish(&w, &s, SESSION, 1, 0)),
        Error::OwnershipConflict
    ));
}

#[test]
fn legacy_launch_without_intent_and_finished_launch_refuse_publication() {
    let w = world();
    let mut task = crate::task_writer_support::running(A);
    task.facts.session_id = None;
    let initial = w
        .store
        .prepare_lifecycle(&request(&w.store, 98), &task, &Gate(true), later(5))
        .unwrap();
    let (revision, fence) = claim(&w.store, &initial.binding);
    let actual = child();
    let evidence = w
        .store
        .apply_lifecycle(
            &initial.binding,
            Some(&fence),
            revision,
            &LifecycleDelta::ChildRecorded(actual.clone()),
            later(5),
        )
        .unwrap();
    let s = SpawnedTask {
        intent: create(A, "session"),
        child: actual,
        fence: evidence.ownership.fence().unwrap(),
        evidence,
    };
    assert!(matches!(
        unchanged(&w, || publish(&w, &s, SESSION, 1, 0)),
        Error::InvalidOwnership
    ));

    let w = world();
    let mut s = spawn_with_session(&w, A, 99, "session", None);
    publish_with_session(&w, &s, "completed", 0, false, None).unwrap();
    s.evidence = w
        .store
        .read_lifecycle(&s.evidence.binding, later(5))
        .unwrap()
        .unwrap();
    assert!(matches!(
        unchanged(&w, || publish(&w, &s, SESSION, 1, 0)),
        Error::OwnershipConflict
    ));
}

struct Quota(QuotaCaptureFact);
impl QuotaCaptureAdmission for Quota {
    fn fact(&self) -> &QuotaCaptureFact {
        &self.0
    }
    fn admit(&self, _: &QuotaCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        Ok(())
    }
}

fn quota(s: &SpawnedTask) -> Quota {
    let stdout_source = FileIdentity {
        device: 1,
        inode: 2,
    };
    let stderr_source = FileIdentity {
        device: 1,
        inode: 3,
    };
    Quota(QuotaCaptureFact {
        diagnostic: FailureDiagnostic {
            category: "usage_limit",
            reason: hf_domain::usage_limit::USAGE_LIMIT_REASON,
            source: DiagnosticSource::Stderr,
            reset_at: None,
        },
        start: 2,
        end: 9,
        digest: digest(b"quota!\n"),
        source_binding: source_binding(
            &hf_storage::Sha256Digest,
            &s.evidence.binding,
            &stdout_source,
            &stderr_source,
        ),
        stdout_source,
        stderr_source,
    })
}

#[test]
fn refusing_session_rolls_back_staged_quota_and_event() {
    let w = world();
    let s = spawn_with_session(&w, A, 100, "session", None);
    let (header, status) = bytes(SESSION);
    let mut observation = s.evidence.observation.clone();
    observation.stdout_end = 10;
    observation.stderr_end = 9;
    let body = br#"{"kind":"progress"}"#.to_vec();
    let events = [hf_storage::EventAppend {
        seq: 1,
        kind: "progress".into(),
        raw_len: body.len() as u64,
        body,
    }];
    let quota = quota(&s);
    let before = snapshot(&w);
    for accept in [false, true] {
        let publication = LifecycleEventPublication {
            session: Some(SessionPublication {
                id: CliSessionId::new(SESSION.into()).unwrap(),
                header: &header,
                status: &status,
                projection: &Gate(accept),
            }),
            events: &events,
            quota: Some(&quota),
            capture: &Gate(true),
        };
        let result = w.store.apply_lifecycle_events(
            &s.evidence.binding,
            Some(&s.fence),
            s.evidence.revision,
            &LifecycleDelta::ObservationCommitted(observation.clone()),
            &publication,
            later(5),
        );
        if accept {
            result.unwrap();
        } else {
            assert!(matches!(result, Err(Error::InvalidOwnership)));
            assert_eq!(snapshot(&w), before);
        }
    }
    assert!(
        w.store
            .read_private_quota_capture(&s.evidence.binding, later(5))
            .unwrap()
            .is_some()
    );
    assert_eq!(crate::fixture_support::total(&w.db(), "event_records"), 1);
}

#[test]
fn session_alone_requires_observation_committed() {
    let w = world();
    let s = spawn_with_session(&w, A, 103, "session", None);
    let (header, status) = bytes(SESSION);
    let mut observation = s.evidence.observation.clone();
    observation.stdout_end = 10;
    let publication = LifecycleEventPublication {
        session: Some(SessionPublication {
            id: CliSessionId::new(SESSION.into()).unwrap(),
            header: &header,
            status: &status,
            projection: &Gate(true),
        }),
        events: &[],
        quota: None,
        capture: &Gate(true),
    };
    assert!(matches!(
        unchanged(&w, || w.store.apply_lifecycle_events(
            &s.evidence.binding,
            Some(&s.fence),
            s.evidence.revision,
            &LifecycleDelta::ExecutionObserved(observation),
            &publication,
            later(5),
        )),
        Error::InvalidEventQuery
    ));
}
