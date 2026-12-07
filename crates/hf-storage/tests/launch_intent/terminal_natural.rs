use super::support::*;
use crate::fixture_support::{A, world};
use hf_application::{
    task_lifecycle::{CaptureAdmissionRefused, DurableCaptureAdmission, DurableCaptureRequest},
    task_runtime::{NaturalResultAdmission, TerminalAdmission, TerminalProjectionValidator},
};
use hf_domain::{
    ownership::Id,
    process::ProcessExit,
    task_lifecycle::{
        CancelRequest, Completeness, ExecutionObservation, LifecycleBinding, ObligationItem,
        ObligationWitness, Requirement, ResultWitness,
    },
};
use hf_storage::{Error, EventAppend, TerminalPublication};

struct Capture;
impl DurableCaptureAdmission for Capture {
    fn admit(&self, _: &DurableCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        Ok(())
    }
}
struct Settlement;
impl TerminalAdmission for Settlement {
    fn admit(
        &self,
        _: &hf_domain::task_lifecycle::LifecycleEvidence,
        observation: &ExecutionObservation,
    ) -> Result<(), hf_application::task_runtime::InvalidIntent> {
        if observation.input_closed && observation.drained {
            Ok(())
        } else {
            Err(hf_application::task_runtime::InvalidIntent)
        }
    }
}
struct Natural;
impl NaturalResultAdmission for Natural {
    fn admit(
        &self,
        _: &hf_domain::task_lifecycle::LifecycleEvidence,
        _: &ExecutionObservation,
    ) -> Result<(), hf_application::task_runtime::InvalidIntent> {
        Ok(())
    }
}
struct Projection;
impl TerminalProjectionValidator for Projection {
    fn validate(
        &self,
        _: &hf_domain::task_lifecycle::LifecycleEvidence,
        facts: &hf_application::task_runtime::TerminalProjectionFacts<'_>,
        _: &[u8],
        _: &[u8],
        _: &[u8],
        event_seq: u64,
    ) -> Result<(), hf_application::task_runtime::InvalidIntent> {
        if facts.output_drained && event_seq == 1 {
            Ok(())
        } else {
            Err(hf_application::task_runtime::InvalidIntent)
        }
    }
}
static CAPTURE: Capture = Capture;
static SETTLEMENT: Settlement = Settlement;
static NATURAL: Natural = Natural;
static PROJECTION: Projection = Projection;

fn observation(binding: &LifecycleBinding, count: usize) -> ExecutionObservation {
    let items = (0..count)
        .map(|index| ObligationItem {
            id: Id::new(format!("{:032x}", index + 4)).unwrap(),
            failed: false,
        })
        .collect();
    ExecutionObservation {
        result: Some(ResultWitness {
            turn: binding.attempt.clone(),
            digest: digest(b"natural result"),
            source_end: 2,
            success: true,
        }),
        exit: ProcessExit::Code(0),
        drained: true,
        input_closed: true,
        stdout_end: 2,
        obligations: Completeness::Complete,
        obligation_witness: Some(ObligationWitness {
            turn: binding.attempt.clone(),
            record_digest: digest(b"natural witness"),
            source_start: 0,
            source_end: 2,
            observed_items: items,
        }),
        requirement: Requirement::Incidental,
        ..ExecutionObservation::default()
    }
}

fn publication<'a>(
    task: &'a hf_storage::TaskCreate,
    observation: &'a ExecutionObservation,
    event: &'a EventAppend,
) -> TerminalPublication<'a> {
    TerminalPublication {
        task,
        observation,
        event,
        capture: &CAPTURE,
        settlement: &SETTLEMENT,
        projection: &PROJECTION,
    }
}

fn terminal_task(spawned: &SpawnedTask) -> hf_storage::TaskCreate {
    let mut task = task_for_spawn(A, &spawned.intent, &spawned.child);
    task.facts.status = "completed".into();
    task.facts.exit_code = Some(0);
    task.facts.finished_at = Some("2026-01-10T10:05:00+00:00".into());
    task.facts.finished_at_us = Some(1_768_039_500_000_000);
    task.facts.output_drained = true;
    task.header = b"{\"status\":\"completed\"}".to_vec();
    task.status = task.header.clone();
    task
}

fn event() -> EventAppend {
    let body = b"{\"kind\":\"task_finished\",\"status\":\"completed\"}".to_vec();
    EventAppend {
        seq: 1,
        kind: "task_finished".into(),
        raw_len: body.len() as u64,
        body,
    }
}

fn publish_natural(
    world: &crate::fixture_support::World,
    spawned: &SpawnedTask,
    observation: &ExecutionObservation,
) -> Result<Option<hf_domain::task_lifecycle::LifecycleEvidence>, Error> {
    let task = terminal_task(spawned);
    let event = event();
    let publication = publication(&task, observation, &event);
    let fence = spawned.evidence.ownership.fence().unwrap();
    world.store.publish_task_terminal_natural(
        &spawned.evidence.binding,
        &fence,
        spawned.evidence.revision,
        &publication,
        &NATURAL,
        later(5),
    )
}

#[test]
fn natural_terminal_accepts_zero_obligations_and_refuses_failed_duplicate_or_unbound_items() {
    let world = world();
    let spawned = spawn_task(&world, A, 81, "Finish naturally.");
    let valid = observation(&spawned.evidence.binding, 0);

    for invalid in [
        {
            let mut value = observation(&spawned.evidence.binding, 1);
            value.obligation_witness.as_mut().unwrap().observed_items[0].failed = true;
            value
        },
        {
            let mut value = observation(&spawned.evidence.binding, 1);
            let item = value.obligation_witness.as_ref().unwrap().observed_items[0].clone();
            value
                .obligation_witness
                .as_mut()
                .unwrap()
                .observed_items
                .push(item);
            value
        },
        {
            let mut value = observation(&spawned.evidence.binding, 0);
            value.result.as_mut().unwrap().turn =
                Id::new("00000000000000000000000000000009".into()).unwrap();
            value
        },
        {
            let mut value = observation(&spawned.evidence.binding, 0);
            value.obligation_witness.as_mut().unwrap().turn =
                Id::new("00000000000000000000000000000009".into()).unwrap();
            value
        },
        {
            let mut value = observation(&spawned.evidence.binding, 0);
            value.requirement = Requirement::Required;
            value
        },
    ] {
        assert!(matches!(
            publish_natural(&world, &spawned, &invalid),
            Err(Error::InvalidOwnership)
        ));
    }
    let published = publish_natural(&world, &spawned, &valid).unwrap().unwrap();
    let reread = world
        .store
        .read_lifecycle(&spawned.evidence.binding, later(5))
        .unwrap()
        .unwrap();
    assert_eq!(reread, published);
    assert!(
        reread
            .observation
            .obligation_witness
            .unwrap()
            .observed_items
            .is_empty()
    );
}

#[test]
fn pending_cancel_fence_blocks_natural_terminal_mutation() {
    let world = world();
    let spawned = spawn_task(&world, A, 82, "Finish naturally.");
    let cancel = CancelRequest {
        binding: spawned.evidence.binding.clone(),
        reason: "user_requested".into(),
        requested_at: "2026-01-10T10:01:00Z".into(),
    };
    world.store.request_cancel(&cancel, later(5)).unwrap();
    let before = world
        .store
        .read_lifecycle(&spawned.evidence.binding, later(5))
        .unwrap()
        .unwrap();
    let candidate = observation(&spawned.evidence.binding, 0);
    let task = terminal_task(&spawned);
    let event = event();
    let publication = publication(&task, &candidate, &event);
    let result = world.store.publish_task_terminal_natural(
        &before.binding,
        &before.ownership.fence().unwrap(),
        before.revision,
        &publication,
        &NATURAL,
        later(5),
    );
    assert!(matches!(result, Ok(None)));
    let after = world
        .store
        .read_lifecycle(&before.binding, later(5))
        .unwrap()
        .unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.observation, before.observation);
    assert!(
        after.cancel.is_none(),
        "request remains pending until owner adoption"
    );
    let status: String = world
        .db()
        .query_row("SELECT status FROM task_facts WHERE id=?1", [A], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(status, "running");
}
