pub(super) use super::super::support::{create, id, later, spawn_task};
use crate::fixture_support::{self, count};
use hf_domain::{
    ownership::Id,
    task_lifecycle::{CancelRequest, LifecycleBinding},
};

pub(super) const REQUESTED_AT: &str = "2026-01-10T10:01:00Z";

pub(super) fn request(binding: LifecycleBinding, requested_at: &str) -> CancelRequest {
    CancelRequest {
        binding,
        reason: "user_requested".into(),
        requested_at: requested_at.into(),
    }
}

pub(super) fn legacy_binding(world: &fixture_support::World, task: &str) -> LifecycleBinding {
    LifecycleBinding {
        task: fixture_support::tid(task),
        operation: id(101),
        attempt: id(102),
        generation: Id::new(world.store.identity().generation.clone()).unwrap(),
    }
}

pub(super) fn cancel_rows(world: &fixture_support::World, task: &str) -> i64 {
    count(&world.db(), "cancel_requests", "task", task)
}

pub(super) fn commit_sequence(world: &fixture_support::World) -> i64 {
    world
        .db()
        .query_row(
            "SELECT value FROM commit_sequence WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

pub(super) fn watermark_sequence(world: &fixture_support::World) -> u64 {
    match hf_application::watermark::decode(
        &std::fs::read(world.root.join(hf_application::watermark::NAME)).unwrap(),
        &world.store.identity().generation,
    ) {
        hf_application::watermark::Decoded::Valid { seq, .. } => seq,
        other => panic!("expected valid commit watermark, got {other:?}"),
    }
}

pub(super) fn release_spawned(
    world: &crate::fixture_support::World,
    spawned: &super::super::support::SpawnedTask,
    evidence: u8,
) -> hf_domain::ownership::Snapshot {
    use hf_domain::{
        ownership::{CaptureAudit, ReleaseProof},
        process::ProcessExit,
    };

    let released = world
        .store
        .ownership_release(
            &spawned.evidence.binding.operation,
            &spawned.evidence.binding.generation,
            spawned.evidence.ownership.revision,
            Some(&spawned.evidence.ownership.fence().unwrap()),
            &ReleaseProof::Terminal {
                evidence: id(evidence),
                owner_dead: true,
                child: spawned.evidence.ownership.child.clone().unwrap(),
                exit: ProcessExit::Code(0),
                drain_complete: true,
                containment_complete: true,
                capture: CaptureAudit::Lossless,
            },
            later(5),
        )
        .unwrap();
    world
        .raw()
        .execute(
            "UPDATE lifecycle_records SET revision=?2 WHERE task=?1",
            rusqlite::params![
                spawned.evidence.binding.task.as_str(),
                released.revision as i64
            ],
        )
        .unwrap();
    released
}
