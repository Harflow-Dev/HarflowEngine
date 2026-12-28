#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Fixtures for the writer-inventory tests: always-admitting gates and a launch walked
//! through the production lifecycle writers.
use super::support::{Fixture, read_revision};
use crate::{SpawnPublication, Store, TaskCreate, TaskFacts, TaskProcess, TerminalPublication};
use hf_application::{
    task_lifecycle::{CaptureAdmissionRefused, DurableCaptureAdmission, DurableCaptureRequest},
    task_runtime::{
        AcceptanceAdmission, InitialIntentValidator, InvalidIntent, PreAgentRefusalAdmission,
        SpawnProjectionFacts, SpawnProjectionValidator, TerminalAdmission, TerminalProjectionFacts,
        TerminalProjectionValidator,
    },
};
use hf_domain::{
    ownership::{Digest, Fence, Id, OwnerClaim, PreparedRequest},
    process::ProcessIdentity,
    task_lifecycle::{LifecycleBinding, LifecycleDelta, LifecycleEvidence},
    task_read::{Coverage, TaskId},
    task_runtime::{AcceptanceReadiness, LaunchIntent, LaunchIntentCreate},
};
use sha2::{Digest as _, Sha256};
use std::time::{Duration, Instant};

pub(super) const TASK: &str = "task-aaaa0001";

pub(super) fn later() -> Instant {
    Instant::now() + Duration::from_secs(5)
}
/// An initialized store with the (empty) task dataset the read paths require.
pub(super) fn init(fixture: &Fixture) -> Store {
    seed_dataset(fixture.initialize())
}
pub(super) fn seed_dataset(store: Store) -> Store {
    let all = Coverage {
        discovery_complete: true,
        ownership_complete: true,
        source_complete: true,
    };
    let empty = crate::TaskFixture {
        rows: Vec::new(),
        launches: Vec::new(),
        coverage: all,
    };
    store.replace_task_fixture(&empty, later()).unwrap();
    store
}
/// Everything the status-batch/list reads serve for one task: the joined record with its
/// chain stop and the artifact manifest summary, as raw values.
pub(super) fn served(fixture: &Fixture, task: &str) -> String {
    let db = fixture.raw();
    let mut out = String::new();
    for sql in [
        crate::statements::record_with_stop(),
        crate::statements::manifest().to_owned(),
    ] {
        let mut statement = db.prepare(&sql).unwrap();
        let columns = statement.column_count();
        let mut rows = statement.query([task]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..columns {
                let value: rusqlite::types::Value = row.get(i).unwrap();
                out.push_str(&format!("{value:?}|"));
            }
            out.push('\n');
        }
        out.push_str("--\n");
    }
    out
}
/// Asserts a no-publish step changed neither the revision nor any served value.
pub(super) fn assert_quiet(fixture: &Fixture, task: &str, before: &(i64, String), step: &str) {
    assert_eq!(revision(fixture), before.0, "{step} must not publish");
    assert_eq!(
        served(fixture, task),
        before.1,
        "{step} changed a served value"
    );
}
pub(super) fn snapshot(fixture: &Fixture, task: &str) -> (i64, String) {
    (revision(fixture), served(fixture, task))
}
pub(super) fn revision(fixture: &Fixture) -> i64 {
    read_revision(&fixture.raw())
}
pub(super) fn digest(bytes: &[u8]) -> Digest {
    Digest::from_sha256_bytes(Sha256::digest(bytes).into())
}
pub(super) fn id(n: u8) -> Id {
    Id::new(format!("{n:032x}")).unwrap()
}
pub(super) fn tid(value: &str) -> TaskId {
    TaskId::new(value.to_owned()).unwrap()
}
pub(super) fn process(pid: u32) -> ProcessIdentity {
    ProcessIdentity::new(
        pid,
        1_768_000_000,
        123_456,
        "01234567-89ab-cdef-0123-456789abcdef".into(),
    )
    .unwrap()
}

/// Admits everything; the writers' own invariants are what these tests exercise.
pub(super) struct Open;
impl InitialIntentValidator for Open {
    fn backend(&self, _intent: &LaunchIntentCreate) -> Result<&'static str, InvalidIntent> {
        Ok("claude")
    }

    fn validate(&self, _: &PreparedRequest, _: &LaunchIntentCreate) -> Result<(), InvalidIntent> {
        Ok(())
    }
}
impl SpawnProjectionValidator for Open {
    fn validate(
        &self,
        _: &LaunchIntent,
        _: &SpawnProjectionFacts<'_>,
        _: &[u8],
        _: &[u8],
        _: &str,
    ) -> Result<(), InvalidIntent> {
        Ok(())
    }
}
impl AcceptanceAdmission for Open {
    fn admit(&self, _: &LifecycleEvidence, _: &AcceptanceReadiness) -> Result<(), InvalidIntent> {
        Ok(())
    }
}
impl PreAgentRefusalAdmission for Open {
    fn admit(&self, _: &LifecycleEvidence, _: &str) -> Result<(), InvalidIntent> {
        Ok(())
    }
}
impl TerminalAdmission for Open {
    fn admit(
        &self,
        _: &LifecycleEvidence,
        _: &hf_domain::task_lifecycle::ExecutionObservation,
    ) -> Result<(), InvalidIntent> {
        Ok(())
    }
}
impl TerminalProjectionValidator for Open {
    fn validate(
        &self,
        _: &LifecycleEvidence,
        _: &TerminalProjectionFacts<'_>,
        _: &[u8],
        _: &[u8],
        _: &[u8],
        _: u64,
    ) -> Result<(), InvalidIntent> {
        Ok(())
    }
}
impl DurableCaptureAdmission for Open {
    fn admit(&self, _: &DurableCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        Ok(())
    }
}

pub(super) fn task(id: &str, status: &str, prompt: &str, child: &ProcessIdentity) -> TaskCreate {
    let done = status != "running";
    TaskCreate {
        facts: TaskFacts {
            id: tid(id),
            backend: "claude".into(),
            repo_path: "/workspace/repo".into(),
            session_id: Some("123e4567-e89b-12d3-a456-426614174000".into()),
            status: status.into(),
            exit_code: done.then_some(if status == "completed" { 0 } else { 1 }),
            started_at: "2026-01-10T10:00:00+00:00".into(),
            started_at_us: 1_768_039_200_000_000,
            finished_at: done.then(|| "2026-01-10T10:05:00+00:00".to_owned()),
            finished_at_us: done.then_some(1_768_039_500_000_000),
            output_drained: done,
            title: Some("First task".into()),
            model: None,
            continuation_of: None,
            chain_root: None,
        },
        header: format!("header:{status}").into_bytes(),
        status: format!("status:{status}").into_bytes(),
        prompt: prompt.into(),
        process: Some(TaskProcess {
            pid: child.pid(),
            start: Some(child.clone()),
        }),
    }
}

/// A launch walked through prepare and claim; the spawn is published by `spawn`.
pub(super) struct Launch {
    pub(super) intent: LaunchIntentCreate,
    pub(super) binding: LifecycleBinding,
    pub(super) fence: Fence,
    pub(super) revision: u64,
    pub(super) child: ProcessIdentity,
}

pub(super) fn prepare(store: &Store, op: u8, task: &str) -> (PreparedRequest, LifecycleEvidence) {
    let payload = format!("launch preparation {op}").into_bytes();
    let request = PreparedRequest {
        operation: id(op),
        session: id(op + 1),
        reservation: id(op + 2),
        attempt: id(op + 3),
        generation: Id::new(store.identity().generation.clone()).unwrap(),
        digest: digest(&payload),
        payload,
    };
    let metadata = b"typed launch metadata".to_vec();
    let intent = LaunchIntentCreate {
        task: tid(task),
        metadata_digest: digest(&metadata),
        metadata,
        prompt: "Run.".into(),
        prompt_digest: digest(b"Run."),
    };
    let evidence = store
        .prepare_launch_intent(&request, &intent, &Open, later())
        .unwrap();
    (request, evidence)
}

pub(super) fn claim(store: &Store, binding: &LifecycleBinding) -> LifecycleEvidence {
    let owner = OwnerClaim {
        owner: id(50),
        nonce: id(51),
        process: process(5000),
    };
    store
        .apply_lifecycle(
            binding,
            None,
            0,
            &LifecycleDelta::OwnerClaimed(owner),
            later(),
        )
        .unwrap()
}

pub(super) fn claimed(store: &Store, op: u8) -> Launch {
    let (_, prepared) = prepare(store, op, TASK);
    let claimed = claim(store, &prepared.binding);
    let intent = store
        .read_launch_intent(&prepared.binding, later())
        .unwrap()
        .unwrap()
        .create;
    Launch {
        intent,
        binding: prepared.binding,
        fence: claimed.ownership.fence().unwrap(),
        revision: claimed.revision,
        child: process(5100),
    }
}

pub(super) fn spawn(store: &Store, launch: &Launch) -> LifecycleEvidence {
    let created = task(TASK, "running", &launch.intent.prompt, &launch.child);
    store
        .publish_launch_spawn(
            &launch.binding,
            &launch.fence,
            launch.revision,
            &SpawnPublication {
                task: &created,
                child: &launch.child,
                projection: &Open,
            },
            later(),
        )
        .unwrap()
}

pub(super) fn terminal(
    store: &Store,
    launch: &Launch,
    at: &LifecycleEvidence,
    status: &str,
    seq: u64,
) -> crate::Result<LifecycleEvidence> {
    let finished = task(TASK, status, &launch.intent.prompt, &launch.child);
    let observation = hf_domain::task_lifecycle::ExecutionObservation {
        result: Some(hf_domain::task_lifecycle::ResultWitness {
            turn: id(90),
            digest: digest(b"result"),
            source_end: 0,
            success: status == "completed",
        }),
        exit: hf_domain::process::ProcessExit::Code(i32::from(status != "completed")),
        drained: true,
        input_closed: true,
        ..at.observation.clone()
    };
    let body = br#"{"kind":"task_finished"}"#.to_vec();
    let event = crate::EventAppend {
        seq,
        kind: "task_finished".into(),
        raw_len: body.len() as u64,
        body,
    };
    store.publish_task_terminal(
        &at.binding,
        &at.ownership.fence().unwrap(),
        at.revision,
        &TerminalPublication {
            task: &finished,
            observation: &observation,
            event: &event,
            capture: &Open,
            settlement: &Open,
            projection: &Open,
        },
        later(),
    )
}

pub(super) fn readiness(child: &ProcessIdentity) -> AcceptanceReadiness {
    AcceptanceReadiness {
        child: child.clone(),
        control_endpoint: "/tmp/hf-owner/control.sock".into(),
        source_binding: digest(b"raw source binding"),
    }
}
