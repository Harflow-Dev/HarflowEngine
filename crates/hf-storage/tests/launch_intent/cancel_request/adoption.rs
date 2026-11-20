use super::support::*;
use crate::fixture_support::{A, world};
use hf_domain::task_lifecycle::{CancelAdoption, CancelIntent, CancelRequestOutcome};

#[test]
fn adoption_is_atomic_fenced_and_idempotent_and_replays_as_recorded() {
    let world = world();
    let spawned = spawn_task(&world, A, 92, "Adopt this cancellation.");
    let first = request(spawned.evidence.binding.clone(), REQUESTED_AT);
    let before_request = commit_sequence(&world);
    let before_request_mark = watermark_sequence(&world);
    world.store.request_cancel(&first, later(5)).unwrap();
    let after_request = commit_sequence(&world);
    assert_eq!(after_request, before_request + 1);
    assert_eq!(watermark_sequence(&world), before_request_mark + 1);
    let fence = spawned.evidence.ownership.fence().unwrap();
    let watch = world.watch();
    let before_adoption = commit_sequence(&world);
    let before_adoption_mark = watermark_sequence(&world);

    let adopted = world
        .store
        .adopt_cancel_request(
            &spawned.evidence.binding,
            &fence,
            spawned.evidence.revision,
            later(5),
        )
        .unwrap();
    let evidence = match adopted {
        CancelAdoption::Adopted(evidence) => evidence,
        CancelAdoption::NoRequest => panic!("the committed request should be adopted"),
    };
    assert_eq!(evidence.revision, spawned.evidence.revision + 1);
    assert_eq!(
        evidence.ownership.revision,
        spawned.evidence.ownership.revision + 1
    );
    assert_eq!(
        evidence.cancel,
        Some(CancelIntent {
            sequence: 1,
            reason: "user_requested".into(),
            accepted_at: REQUESTED_AT.into(),
        })
    );
    assert_eq!(world.watch(), watch + 1);
    assert_eq!(commit_sequence(&world), before_adoption + 1);
    assert_eq!(watermark_sequence(&world), before_adoption_mark + 1);
    assert!(
        !world
            .store
            .pending_cancel_request(&spawned.evidence.binding, later(5))
            .unwrap()
    );
    assert_eq!(
        world.store.request_cancel(&first, later(5)).unwrap(),
        CancelRequestOutcome::Recorded {
            intent: evidence.cancel.clone().unwrap(),
            status: "running".into(),
        }
    );
    assert_eq!(commit_sequence(&world), before_adoption + 1);
    assert_eq!(watermark_sequence(&world), before_adoption_mark + 1);

    assert_eq!(
        world
            .store
            .adopt_cancel_request(
                &spawned.evidence.binding,
                &evidence.ownership.fence().unwrap(),
                evidence.revision,
                later(5),
            )
            .unwrap(),
        CancelAdoption::NoRequest
    );
    let repeated = world
        .store
        .read_lifecycle(&spawned.evidence.binding, later(5))
        .unwrap()
        .unwrap();
    assert_eq!(repeated.revision, evidence.revision);
    assert_eq!(repeated.ownership.revision, evidence.ownership.revision);
}

#[test]
fn empty_adoption_and_stale_fence_do_not_change_revisions_or_consume_request() {
    let world = world();
    let spawned = spawn_task(&world, A, 93, "Wait for a request.");
    let original = spawned.evidence.clone();
    let fence = original.ownership.fence().unwrap();
    let watch = world.watch();
    let before_empty_adoption = commit_sequence(&world);
    let before_empty_mark = watermark_sequence(&world);

    assert_eq!(
        world
            .store
            .adopt_cancel_request(&original.binding, &fence, original.revision, later(5))
            .unwrap(),
        CancelAdoption::NoRequest
    );
    assert_eq!(world.watch(), watch);
    assert_eq!(commit_sequence(&world), before_empty_adoption);
    assert_eq!(watermark_sequence(&world), before_empty_mark);

    let first = request(original.binding.clone(), REQUESTED_AT);
    world.store.request_cancel(&first, later(5)).unwrap();
    let mut stale = fence;
    stale.revision += 1;
    assert!(matches!(
        world
            .store
            .adopt_cancel_request(&original.binding, &stale, original.revision, later(5)),
        Err(hf_storage::Error::StaleOwnership | hf_storage::Error::OwnershipConflict)
    ));
    assert!(
        world
            .store
            .pending_cancel_request(&original.binding, later(5))
            .unwrap()
    );
    assert_eq!(commit_sequence(&world), before_empty_adoption + 1);
    assert_eq!(watermark_sequence(&world), before_empty_mark + 1);
    let unchanged = world
        .store
        .read_lifecycle(&original.binding, later(5))
        .unwrap()
        .unwrap();
    assert_eq!(unchanged.revision, original.revision);
    assert_eq!(unchanged.ownership.revision, original.ownership.revision);
}

#[test]
fn a_fresh_released_task_refuses_a_new_cancel_request() {
    let world = world();
    let spawned = spawn_task(&world, A, 103, "Refuse cancellation after release.");
    let released = release_spawned(&world, &spawned, 104);
    assert_eq!(released.phase, hf_domain::ownership::Phase::Released);
    let current = world
        .store
        .read_lifecycle(&spawned.evidence.binding, later(5))
        .unwrap()
        .unwrap();
    let request = request(current.binding.clone(), REQUESTED_AT);
    let watch = world.watch();
    let sequence = commit_sequence(&world);
    let watermark = watermark_sequence(&world);

    assert_eq!(
        world.store.request_cancel(&request, later(5)).unwrap(),
        CancelRequestOutcome::UnknownTask
    );
    assert_eq!(cancel_rows(&world, A), 0);
    assert_eq!(world.watch(), watch);
    assert_eq!(commit_sequence(&world), sequence);
    assert_eq!(watermark_sequence(&world), watermark);
}
