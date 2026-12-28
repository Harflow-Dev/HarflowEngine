use super::*;
use hf_application::{
    task_lifecycle::{
        CaptureAdmissionRefused, DurableCaptureAdmission, DurableCaptureRequest,
        InitialProjectionFacts, InvalidInitialProjection, SessionProjectionValidator,
    },
    task_runtime::{
        InitialIntentValidator, InvalidIntent, SpawnProjectionFacts, SpawnProjectionValidator,
    },
};
use hf_domain::{
    ownership::{Id, OwnerClaim, PreparedRequest},
    process::ProcessIdentity,
    task_launch::CliSessionId,
    task_lifecycle::{LifecycleDelta, LifecycleEvidence},
    task_runtime::{LaunchIntent, LaunchIntentCreate},
};
use hf_storage::{
    LifecycleEventPublication, SessionPublication, SpawnPublication, Store, TaskCreate, TaskProcess,
};

const SESSION: &str = "123e4567-e89b-12d3-a456-426614174000";

struct Gate;
impl InitialIntentValidator for Gate {
    fn backend(&self, _intent: &LaunchIntentCreate) -> Result<&'static str, InvalidIntent> {
        Ok("claude")
    }

    fn validate(&self, _: &PreparedRequest, _: &LaunchIntentCreate) -> Result<(), InvalidIntent> {
        Ok(())
    }
}
impl SpawnProjectionValidator for Gate {
    fn validate(
        &self,
        _: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        _: &[u8],
        _: &[u8],
        _: &str,
    ) -> Result<(), InvalidIntent> {
        if facts.initial.session_id.is_none() {
            Ok(())
        } else {
            Err(InvalidIntent)
        }
    }
}
impl DurableCaptureAdmission for Gate {
    fn admit(&self, _: &DurableCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        Ok(())
    }
}
impl SessionProjectionValidator for Gate {
    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &InitialProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
    ) -> Result<(), InvalidInitialProjection> {
        let expected = hf_interfaces::task_runtime::spawn_projection_for(facts, None)
            .map_err(|_| InvalidInitialProjection)?;
        if intent.create.metadata == b"fixture" && expected.0 == header && expected.1 == status {
            Ok(())
        } else {
            Err(InvalidInitialProjection)
        }
    }
}

fn identity(pid: u32) -> ProcessIdentity {
    ProcessIdentity::new(
        pid,
        1_767_225_600,
        0,
        "01234567-89ab-cdef-0123-456789abcdef".into(),
    )
    .unwrap()
}

fn spawn(store: &Store, task: &TaskCreate, child: &ProcessIdentity) -> LifecycleEvidence {
    use hf_application::owner_runtime::DigestPort;
    let stable_id = |number: u32| Id::new(format!("{number:032x}")).unwrap();
    let digest = hf_storage::Sha256Digest;
    let request = PreparedRequest {
        operation: stable_id(1),
        session: stable_id(2),
        reservation: stable_id(3),
        attempt: stable_id(4),
        generation: Id::new(store.identity().generation.clone()).unwrap(),
        payload: b"prepared".to_vec(),
        digest: digest.digest_parts(&[b"prepared"]),
    };
    let intent = LaunchIntentCreate {
        task: task.facts.id.clone(),
        metadata: b"fixture".to_vec(),
        metadata_digest: digest.digest_parts(&[b"fixture"]),
        prompt: task.prompt.clone(),
        prompt_digest: digest.digest_parts(&[task.prompt.as_bytes()]),
    };
    let initial = store
        .prepare_launch_intent(&request, &intent, &Gate, later())
        .unwrap();
    let claimed = store
        .apply_lifecycle(
            &initial.binding,
            None,
            initial.revision,
            &LifecycleDelta::OwnerClaimed(OwnerClaim {
                owner: stable_id(5),
                nonce: stable_id(6),
                process: identity(5101),
            }),
            later(),
        )
        .unwrap();
    store
        .publish_launch_spawn(
            &initial.binding,
            &claimed.ownership.fence().unwrap(),
            claimed.revision,
            &SpawnPublication {
                task,
                child,
                projection: &Gate,
            },
            later(),
        )
        .unwrap()
}

fn project(f: &hf_storage::FixtureFacts, session_id: Option<&str>) -> (Vec<u8>, Vec<u8>) {
    hf_interfaces::task_runtime::spawn_projection_for(
        &InitialProjectionFacts {
            task: &f.id,
            backend: &f.backend,
            repo_path: &f.repo_path,
            session_id,
            status: &f.status,
            started_at: &f.started_at,
            title: None,
            model: None,
            continuation_of: None,
            chain_root: None,
        },
        None,
    )
    .unwrap()
}

#[test]
fn published_session_projections_read_through_status_document() {
    let _one = exclusive();
    let scratch = scratch("session-publication");
    let root = scratch.0.join("store");
    let writer = store(&root);
    let mut facts = task(1, "running", None, 0, "/r").facts;
    facts.session_id = None;
    facts.output_drained = false;
    facts.started_at_us = hf_domain::timestamp::parse_micros(&facts.started_at).unwrap();

    let child = identity(5102);
    let (header, status) = project(&facts, Some(SESSION));
    let initial = project(&facts, None);
    let task = TaskCreate {
        facts,
        header: initial.0,
        status: initial.1,
        prompt: "fixture prompt".into(),
        process: Some(TaskProcess {
            pid: child.pid(),
            start: Some(child.clone()),
        }),
    };
    let spawned = spawn(&writer, &task, &child);
    publish_and_watch(&root, &writer, &spawned, &header, &status);
    drop(writer);
    let reply = ctl(&root, &["status", task.facts.id.as_str()]);
    assert_eq!(reply.status.code(), Some(0), "{}", text(&reply));
    assert!(text(&reply).contains(&format!(r#""session_id":"{SESSION}""#)));
}

fn publish_and_watch(
    root: &std::path::Path,
    writer: &Store,
    spawned: &LifecycleEvidence,
    header: &[u8],
    status: &[u8],
) {
    use hf_domain::task_watch::{WatchRequest, WatchState};
    let watcher = hf_storage::WatchSession::new(
        root,
        Limits::default(),
        hf_interfaces::watch_codec::WatchJsonCodec,
        hf_storage::RealWatchControl::default(),
        hf_platform::lease::shared(),
    );
    let open = watcher.open(later()).unwrap().unwrap();
    let baseline = open
        .watch(
            &WatchRequest {
                cursor: None,
                wait_seconds: 0,
            },
            later(),
        )
        .unwrap();
    assert_eq!(baseline.state, WatchState::Baseline);
    let mut next = spawned.observation.clone();
    next.stdout_end = 1;
    writer
        .apply_lifecycle_events(
            &spawned.binding,
            spawned.ownership.fence().as_ref(),
            spawned.revision,
            &LifecycleDelta::ObservationCommitted(next),
            &LifecycleEventPublication {
                session: Some(SessionPublication {
                    id: CliSessionId::new(SESSION.into()).unwrap(),
                    header,
                    status,
                    projection: &Gate,
                }),
                events: &[],
                quota: None,
                capture: &Gate,
            },
            later(),
        )
        .unwrap();
    let result = open
        .watch(
            &WatchRequest {
                cursor: baseline.cursor,
                wait_seconds: 0,
            },
            later(),
        )
        .unwrap();
    assert_eq!(result.state, WatchState::Changed);
}
