use super::{support::*, terminal::publish_with_session};
use crate::fixture_support::{A, World, world};
use hf_application::task_lifecycle::{
    CaptureAdmissionRefused, DurableCaptureAdmission, DurableCaptureRequest,
    InitialProjectionFacts, InvalidInitialProjection, SessionProjectionValidator,
};
use hf_domain::{
    task_launch::CliSessionId,
    task_lifecycle::{LifecycleDelta, LifecycleEvidence},
    task_runtime::LaunchIntent,
};
use hf_storage::{Error, LifecycleEventPublication, ReadSession, SessionPublication};
use rusqlite::types::Value;

const OTHER: &str = "223e4567-e89b-12d3-a456-426614174000";

struct Gate(bool);
impl DurableCaptureAdmission for Gate {
    fn admit(&self, _: &DurableCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        if self.0 {
            Ok(())
        } else {
            Err(CaptureAdmissionRefused)
        }
    }
}

fn bytes(session: &str) -> (Vec<u8>, Vec<u8>) {
    (
        format!(r#"{{"session_id":"{session}"}}"#).into_bytes(),
        format!(r#"{{"session_id":"{session}","status":"running"}}"#).into_bytes(),
    )
}

impl SessionProjectionValidator for Gate {
    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &InitialProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
    ) -> Result<(), InvalidInitialProjection> {
        let expected = bytes(facts.session_id.ok_or(InvalidInitialProjection)?);
        if self.0
            && intent.create.task == *facts.task
            && intent.create.prompt == "session"
            && facts.status == "running"
            && header == expected.0
            && status == expected.1
        {
            Ok(())
        } else {
            Err(InvalidInitialProjection)
        }
    }
}

fn publish(
    w: &World,
    s: &SpawnedTask,
    id: &str,
    stdout: u64,
    stderr: u64,
) -> Result<LifecycleEvidence, Error> {
    let (header, status) = bytes(id);
    let publication = SessionPublication {
        id: CliSessionId::new(id.into()).unwrap(),
        header: &header,
        status: &status,
        projection: &Gate(true),
    };
    apply(w, s, stdout, stderr, publication, &Gate(true))
}

fn apply(
    w: &World,
    s: &SpawnedTask,
    stdout: u64,
    stderr: u64,
    session: SessionPublication<'_>,
    capture: &dyn DurableCaptureAdmission,
) -> Result<LifecycleEvidence, Error> {
    let mut observation = s.evidence.observation.clone();
    observation.stdout_end = stdout;
    observation.stderr_end = stderr;
    w.store.apply_lifecycle_events(
        &s.evidence.binding,
        Some(&s.fence),
        s.evidence.revision,
        &LifecycleDelta::ObservationCommitted(observation),
        &LifecycleEventPublication {
            session: Some(session),
            events: &[],
            quota: None,
            capture,
        },
        later(5),
    )
}

fn snapshot(w: &World) -> Vec<Vec<Value>> {
    let db = w.db();
    [
        "task_facts",
        "task_headers",
        "lifecycle_records",
        "event_records",
        "event_streams",
        "private_quota_captures",
        "task_watch_meta",
        "task_dataset",
    ]
    .into_iter()
    .flat_map(|table| {
        let mut statement = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = statement.column_count();
        statement
            .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
            .unwrap()
            .collect::<Result<Vec<Vec<Value>>, _>>()
            .unwrap()
    })
    .collect()
}

fn unchanged(w: &World, action: impl FnOnce() -> Result<LifecycleEvidence, Error>) -> Error {
    let before = snapshot(w);
    let error = action().unwrap_err();
    assert_eq!(snapshot(w), before);
    error
}

#[test]
fn first_session_refreshes_both_blobs_header_and_watch_and_survives_reopen() {
    let w = world();
    let s = spawn_with_session(&w, A, 91, "session", None);
    let watch = w.watch();
    publish(&w, &s, SESSION, 1, 0).unwrap();
    assert_eq!(w.watch(), watch + 1);
    let root = w.root.clone();
    drop(w.store);
    let read = ReadSession::open(
        &root,
        crate::common::default_limits(),
        later(5),
        crate::common::lease::lease_port(),
    )
    .unwrap();
    read.snapshot(later(5), |snap| {
        let record = snap.record(&s.evidence.binding.task)?.unwrap();
        assert_eq!(record.facts.session_id.as_deref(), Some(SESSION));
        assert_eq!((record.header, record.status_blob.unwrap()), bytes(SESSION));
        Ok(())
    })
    .unwrap();
    let db = rusqlite::Connection::open(root.join(crate::fixture_support::MAIN)).unwrap();
    let session: String = crate::fixture_support::one(&db, "SELECT session FROM task_headers", []);
    assert_eq!(session, SESSION);
}

#[test]
fn equal_and_different_second_sessions_are_refused_without_changes() {
    let w = world();
    let mut s = spawn_with_session(&w, A, 92, "session", None);
    s.evidence = publish(&w, &s, SESSION, 1, 0).unwrap();
    for id in [SESSION, OTHER] {
        assert!(matches!(
            unchanged(&w, || publish(&w, &s, id, 2, 0)),
            Error::SessionAlreadyRecorded
        ));
    }
}

#[test]
fn no_stdout_progress_and_stderr_only_are_refused() {
    let w = world();
    let s = spawn_with_session(&w, A, 93, "session", None);
    for stderr in [0, 10] {
        assert!(matches!(
            unchanged(&w, || publish(&w, &s, SESSION, 0, stderr)),
            Error::InvalidOwnership
        ));
    }
}

struct AnyProjection;
impl SessionProjectionValidator for AnyProjection {
    fn validate(
        &self,
        _: &LaunchIntent,
        _: &InitialProjectionFacts<'_>,
        _: &[u8],
        _: &[u8],
    ) -> Result<(), InvalidInitialProjection> {
        Ok(())
    }
}

#[test]
fn projection_and_capture_refusals_are_atomic() {
    let w = world();
    let s = spawn_with_session(&w, A, 94, "session", None);
    let (header, status) = bytes(SESSION);
    for (capture, projection) in [(false, true), (true, false)] {
        let session = SessionPublication {
            id: CliSessionId::new(SESSION.into()).unwrap(),
            header: &header,
            status: &status,
            projection: &Gate(projection),
        };
        assert!(matches!(
            unchanged(&w, || apply(&w, &s, 1, 0, session, &Gate(capture))),
            Error::InvalidOwnership
        ));
    }
}

#[test]
fn storage_bounds_both_projections_even_when_the_validator_accepts() {
    let w = world();
    let s = spawn_with_session(&w, A, 94, "session", None);
    let limit = vec![b' '; hf_storage::TASK_PROJECTION_BYTES];
    let over = vec![b' '; hf_storage::TASK_PROJECTION_BYTES + 1];
    let session = |header, status| SessionPublication {
        id: CliSessionId::new(SESSION.into()).unwrap(),
        header,
        status,
        projection: &AnyProjection,
    };
    for (header, status) in [(&over, &limit), (&limit, &over)] {
        assert!(matches!(
            unchanged(&w, || apply(
                &w,
                &s,
                1,
                0,
                session(header, status),
                &Gate(true)
            )),
            Error::InvalidOwnership
        ));
    }
    apply(&w, &s, 1, 0, session(&limit, &limit), &Gate(true)).unwrap();
}

#[test]
fn stale_fence_or_revision_cannot_publish() {
    let w = world();
    let mut s = spawn_with_session(&w, A, 95, "session", None);
    s.fence.revision += 1;
    assert!(matches!(
        unchanged(&w, || publish(&w, &s, SESSION, 1, 0)),
        Error::StaleOwnership
    ));
    s.fence.revision -= 1;
    s.evidence.revision -= 1;
    assert!(matches!(
        unchanged(&w, || publish(&w, &s, SESSION, 1, 0)),
        Error::StaleOwnership
    ));
}

#[test]
fn settlement_must_repeat_the_stored_session_including_absence() {
    for stored in [None, Some(SESSION)] {
        let w = world();
        let mut s = spawn_with_session(&w, A, 96, "session", None);
        if let Some(id) = stored {
            s.evidence = publish(&w, &s, id, 1, 0).unwrap();
        }
        for proposed in [None, Some(SESSION), Some(OTHER)] {
            if proposed != stored {
                let before = snapshot(&w);
                assert!(matches!(
                    publish_with_session(&w, &s, "completed", 0, false, proposed),
                    Err(Error::InvalidOwnership)
                ));
                assert_eq!(snapshot(&w), before);
            }
        }
        publish_with_session(&w, &s, "completed", 0, false, stored).unwrap();
        let record = w
            .session()
            .snapshot(later(5), |snap| snap.record(&s.evidence.binding.task))
            .unwrap()
            .unwrap();
        assert_eq!(record.facts.session_id.as_deref(), stored);
        let id = stored.map_or_else(|| "null".into(), |id| format!(r#""{id}""#));
        let expected = format!(r#"{{"status":"completed","session_id":{id}}}"#);
        assert_eq!(record.header, expected.as_bytes());
        assert_eq!(record.status_blob.as_deref(), Some(expected.as_bytes()));
    }
}

mod competition;
mod guards;
