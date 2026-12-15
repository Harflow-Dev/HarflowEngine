use super::support::*;
use crate::fixture_support::{self, A, world};
use hf_application::task_runtime::{
    InitialUserMessage, InvalidIntent, SpawnProjectionFacts, SpawnProjectionValidator,
};
use hf_domain::{
    event_read::{CaptureState, EventFilter, EventQuery},
    task_lifecycle::ExecutionObservation,
    task_runtime::LaunchIntent,
};
use hf_storage::Error;
use std::cell::Cell;

struct MessageGate {
    base: SpawnGate,
    emit: bool,
    truncated: bool,
    calls: Cell<usize>,
}

impl MessageGate {
    fn new(emit: bool, truncated: bool) -> Self {
        Self {
            base: SpawnGate::new(false),
            emit,
            truncated,
            calls: Cell::new(0),
        }
    }

    fn body(task: &str) -> Vec<u8> {
        format!(r#"{{"kind":"user_message","seq":1,"task_id":"{task}","text":"Summarize.","source":"initial"}}"#).into_bytes()
    }
}

impl SpawnProjectionValidator for MessageGate {
    fn validate(
        &self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
        header: &[u8],
        status: &[u8],
        prompt: &str,
    ) -> Result<(), InvalidIntent> {
        self.base.validate(intent, facts, header, status, prompt)
    }

    fn initial_user_message(
        &self,
        intent: &LaunchIntent,
        facts: &SpawnProjectionFacts<'_>,
    ) -> Result<Option<InitialUserMessage>, InvalidIntent> {
        self.calls.set(self.calls.get() + 1);
        assert_eq!(intent.create.prompt, "Summarize.");
        Ok(self.emit.then(|| InitialUserMessage {
            body: Self::body(facts.initial.task.as_str()),
            truncated: self.truncated,
        }))
    }
}

#[test]
fn t2_publishes_the_initial_event_and_observation_with_one_watch_change() {
    for truncated in [false, true] {
        let world = world();
        let intent = create(A, "Summarize.");
        let prepared = world
            .store
            .prepare_launch_intent(
                &request(&world.store, 90),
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
        let gate = MessageGate::new(true, truncated);
        let publication = spawn_publication(&task, &child, &gate);
        let watch = world.watch();
        let committed = world
            .store
            .publish_launch_spawn(&prepared.binding, &fence, revision, &publication, later(5))
            .unwrap();
        let body = MessageGate::body(A);
        assert_eq!(committed.revision, revision + 1);
        assert_eq!(committed.ownership.revision, fence.revision + 1);
        assert_eq!(world.watch(), watch + 1);
        assert_eq!(
            committed.observation,
            ExecutionObservation {
                normalized_event_bytes: body.len() as u64 + 1,
                event_projection_truncated: truncated,
                ..ExecutionObservation::default()
            }
        );
        let page = world
            .store
            .event_read(
                &EventQuery {
                    task: fixture_support::tid(A),
                    limit: 10,
                    filter: EventFilter::All,
                    from_oldest: true,
                    cursor: None,
                },
                later(5),
            )
            .unwrap();
        assert_eq!(page.events.len(), 1);
        let event = &page.events[0];
        assert_eq!(
            (event.seq, event.kind.as_deref(), event.start, event.end),
            (Some(1), Some("user_message"), 0, body.len() as u64 + 1)
        );
        assert_eq!(event.body, body);
        let facts = page.facts.unwrap();
        assert!(facts.available);
        assert_eq!(facts.capture, CaptureState::Live);
        assert!(
            world
                .store
                .publish_launch_spawn(&prepared.binding, &fence, revision, &publication, later(5),)
                .is_err()
        );
        assert_eq!(world.watch(), watch + 1);
        assert_eq!(gate.calls.get(), 1);
        assert_eq!(
            fixture_support::count(&world.db(), "event_records", "task", A),
            1
        );
    }
}

#[test]
fn t2_without_a_message_leaves_the_log_and_observation_uncreated() {
    let world = world();
    let intent = create(A, "Summarize.");
    let prepared = world
        .store
        .prepare_launch_intent(
            &request(&world.store, 91),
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
    let gate = MessageGate::new(false, false);
    let committed = world
        .store
        .publish_launch_spawn(
            &prepared.binding,
            &fence,
            revision,
            &spawn_publication(&task, &child, &gate),
            later(5),
        )
        .unwrap();
    assert_eq!(committed.observation, ExecutionObservation::default());
    assert_eq!(
        fixture_support::count(&world.db(), "event_streams", "task", A),
        0
    );
    assert_eq!(
        fixture_support::count(&world.db(), "event_records", "task", A),
        0
    );
}

#[test]
fn late_failure_rolls_back_the_initial_event_and_all_spawn_rows() {
    let world = world();
    let intent = create(A, "Summarize.");
    let prepared = world
        .store
        .prepare_launch_intent(
            &request(&world.store, 92),
            &intent,
            &IntentGate {
                refuse: false,
                calls: Cell::new(0),
            },
            later(5),
        )
        .unwrap();
    let (revision, fence) = claim(&world.store, &prepared.binding);
    let before = world
        .store
        .read_lifecycle(&prepared.binding, later(5))
        .unwrap()
        .unwrap();
    let watch = world.watch();
    world
        .raw()
        .execute_batch(
            "CREATE TRIGGER reject_initial_message BEFORE UPDATE ON lifecycle_records
         BEGIN SELECT RAISE(ABORT, 'injected after event append'); END;",
        )
        .unwrap();
    let child = child();
    let task = task_for_spawn(A, &intent, &child);
    let gate = MessageGate::new(true, false);
    let error = world
        .store
        .publish_launch_spawn(
            &prepared.binding,
            &fence,
            revision,
            &spawn_publication(&task, &child, &gate),
            later(5),
        )
        .unwrap_err();
    assert!(matches!(error, Error::Sqlite(_)));
    assert_eq!(gate.calls.get(), 1);
    assert_eq!(world.watch(), watch);
    for (table, key) in [
        ("task_facts", "id"),
        ("task_headers", "id"),
        ("task_prompts", "task"),
        ("task_processes", "task"),
        ("event_streams", "task"),
        ("event_records", "task"),
    ] {
        assert_eq!(
            fixture_support::count(&world.db(), table, key, A),
            0,
            "{table}"
        );
    }
    assert_eq!(
        world
            .store
            .read_lifecycle(&prepared.binding, later(5))
            .unwrap()
            .unwrap(),
        before
    );
}
