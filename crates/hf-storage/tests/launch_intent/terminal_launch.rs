//! Terminal publication reads the launch metadata the task was stored with, never one the caller
//! supplies, and hands exactly those bytes to the projection validator.
use super::support::*;
use crate::fixture_support::{A, World, count, one, world};
use hf_application::{
    task_lifecycle::{CaptureAdmissionRefused, DurableCaptureAdmission, DurableCaptureRequest},
    task_runtime::{InvalidIntent, TerminalProjectionFacts, TerminalProjectionValidator},
};
use hf_domain::{
    ownership::Phase,
    process::ProcessExit,
    task_lifecycle::{ExecutionObservation, LifecycleEvidence, ResultWitness},
    task_runtime::LaunchIntentCreate,
};
use hf_storage::{Error, EventAppend};
use std::cell::{Cell, RefCell};

/// A v2-shaped launch document: storage never parses it, it only stores and forwards the bytes.
const V2: &[u8] = br#"{"version":1,"policy":"public-task-v2","permission":"read_only","launch":{"max_turns":3,"network":null,"reasoning_effort":null,"stdin":"positional"}}"#;
const LEGACY: &[u8] =
    br#"{"version":1,"policy":"first-public-task-v1","permission":"unrestricted"}"#;

struct Capture;
impl DurableCaptureAdmission for Capture {
    fn admit(&self, _: &DurableCaptureRequest<'_>) -> Result<(), CaptureAdmissionRefused> {
        Ok(())
    }
}
/// Accepts only a projection built from `expected`, and records every metadata it was given.
struct MetadataGate {
    expected: Vec<u8>,
    seen: RefCell<Vec<Option<Vec<u8>>>>,
    calls: Cell<usize>,
}
impl TerminalProjectionValidator for MetadataGate {
    fn validate(
        &self,
        _: &LifecycleEvidence,
        facts: &TerminalProjectionFacts<'_>,
        _: &[u8],
        _: &[u8],
        _: &[u8],
        _: u64,
    ) -> Result<(), InvalidIntent> {
        self.calls.set(self.calls.get() + 1);
        self.seen
            .borrow_mut()
            .push(facts.launch_metadata.map(<[u8]>::to_vec));
        if facts.launch_metadata == Some(self.expected.as_slice()) {
            Ok(())
        } else {
            Err(InvalidIntent)
        }
    }
}

fn intent(task: &str, metadata: &[u8]) -> LaunchIntentCreate {
    LaunchIntentCreate {
        metadata: metadata.to_vec(),
        metadata_digest: digest(metadata),
        ..create(task, "Run with a stored launch.")
    }
}
fn spawn_with(world: &World, operation: u8, intent: LaunchIntentCreate) -> SpawnedTask {
    let prepared = world
        .store
        .prepare_launch_intent(
            &request(&world.store, operation),
            &intent,
            &IntentGate {
                refuse: false,
                calls: Cell::new(0),
            },
            later(5),
        )
        .unwrap();
    let (revision, fence) = claim(&world.store, &prepared.binding);
    let child = child();
    let task = task_for_spawn(A, &intent, &child);
    let spawned = world
        .store
        .publish_launch_spawn(
            &prepared.binding,
            &fence,
            revision,
            &spawn_publication(&task, &child, &SpawnGate::new(false)),
            later(5),
        )
        .unwrap();
    SpawnedTask {
        intent,
        fence: spawned.ownership.fence().unwrap(),
        evidence: spawned,
        child,
    }
}
fn finish(task: &mut hf_storage::TaskCreate) {
    task.facts.status = "completed".into();
    task.facts.exit_code = Some(0);
    task.facts.finished_at = Some("2026-01-10T10:05:00+00:00".into());
    task.facts.finished_at_us = Some(1_768_039_500_000_000);
    task.facts.output_drained = true;
    task.header = b"{\"status\":\"completed\"}".to_vec();
    task.status = task.header.clone();
}
fn publish(world: &World, spawned: &SpawnedTask, gate: &MetadataGate) -> Result<(), Error> {
    let mut task = task_for_spawn(A, &spawned.intent, &spawned.child);
    finish(&mut task);
    let observation = ExecutionObservation {
        result: Some(ResultWitness {
            turn: id(90),
            digest: digest(b"result"),
            source_end: 0,
            success: true,
        }),
        exit: ProcessExit::Code(0),
        drained: true,
        input_closed: true,
        ..ExecutionObservation::default()
    };
    let body = b"{\"kind\":\"task_finished\"}".to_vec();
    let event = EventAppend {
        seq: 1,
        kind: "task_finished".into(),
        raw_len: body.len() as u64,
        body,
    };
    let settlement = TerminalAdmissionGate {
        refuse: false,
        calls: Cell::new(0),
    };
    let publication =
        terminal_publication(&task, &observation, &event, &Capture, &settlement, gate);
    let fence = spawned.evidence.ownership.fence().unwrap();
    world
        .store
        .publish_task_terminal(
            &spawned.evidence.binding,
            &fence,
            spawned.evidence.revision,
            &publication,
            later(5),
        )
        .map(|_| ())
}
fn gate(expected: &[u8]) -> MetadataGate {
    MetadataGate {
        expected: expected.to_vec(),
        seen: RefCell::new(Vec::new()),
        calls: Cell::new(0),
    }
}

#[test]
fn the_validator_receives_the_stored_v2_metadata_and_publication_succeeds() {
    let world = world();
    let spawned = spawn_with(&world, 91, intent(A, V2));
    let validator = gate(V2);
    publish(&world, &spawned, &validator).unwrap();
    assert_eq!(*validator.seen.borrow(), vec![Some(V2.to_vec())]);
    assert_eq!(
        one::<String>(
            &world.db(),
            "SELECT status FROM task_facts WHERE id=?1",
            [A]
        ),
        "completed"
    );
    assert_eq!(
        one::<i64>(
            &world.db(),
            "SELECT eof_seq FROM event_streams WHERE task=?1",
            [A]
        ),
        1
    );
    let evidence = world
        .store
        .read_lifecycle(&spawned.evidence.binding, later(5))
        .unwrap()
        .unwrap();
    assert_eq!(evidence.ownership.phase, Phase::SpawnObserved);
}

#[test]
fn the_legacy_metadata_is_forwarded_the_same_way() {
    let world = world();
    let spawned = spawn_with(&world, 92, intent(A, LEGACY));
    let validator = gate(LEGACY);
    publish(&world, &spawned, &validator).unwrap();
    assert_eq!(*validator.seen.borrow(), vec![Some(LEGACY.to_vec())]);
}

#[test]
fn tampered_stored_metadata_refuses_the_publication_and_changes_nothing() {
    let world = world();
    let spawned = spawn_with(&world, 93, intent(A, V2));
    // The caller's view of the launch is still V2; the stored bytes are no longer.
    let tampered = V2
        .iter()
        .map(|b| if *b == b'3' { b'9' } else { *b })
        .collect::<Vec<u8>>();
    world
        .raw()
        .execute(
            "UPDATE lifecycle_intents SET metadata=?1 WHERE task=?2",
            rusqlite::params![tampered, A],
        )
        .unwrap();
    let validator = gate(V2);
    let before = world.watch();
    let result = publish(&world, &spawned, &validator);
    assert!(matches!(result, Err(Error::InvalidOwnership)), "{result:?}");
    // Whichever check caught it, the validator never accepted a different document.
    assert!(
        validator
            .seen
            .borrow()
            .iter()
            .all(|seen| seen.as_deref() == Some(tampered.as_slice()))
    );
    assert_eq!(world.watch(), before);
    assert_eq!(
        one::<String>(
            &world.db(),
            "SELECT status FROM task_facts WHERE id=?1",
            [A]
        ),
        "running"
    );
    assert_eq!(count(&world.db(), "event_streams", "task", A), 0);
}

#[test]
fn a_validator_that_judges_the_stored_launch_wrong_refuses_without_publishing() {
    let world = world();
    let spawned = spawn_with(&world, 94, intent(A, V2));
    let validator = gate(LEGACY);
    let before = world.watch();
    assert!(matches!(
        publish(&world, &spawned, &validator),
        Err(Error::InvalidOwnership)
    ));
    assert_eq!(validator.calls.get(), 1);
    assert_eq!(world.watch(), before);
    assert_eq!(count(&world.db(), "event_streams", "task", A), 0);
}
