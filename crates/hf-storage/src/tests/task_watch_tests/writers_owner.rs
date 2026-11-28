#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `ownership_cancel` and `ownership_release` against a lifecycle-linked, served task. Both
//! drop the served owner (the join needs `o.revision == phase + cancelled <= l.revision` and
//! no release proof) and so must publish; neither has a production caller today.
use super::{support::Fixture, writers_support::*};
use hf_domain::{
    ownership::{CaptureAudit, ReleaseProof},
    process::ProcessExit,
};

#[test]
fn ownership_cancel_on_a_linked_task_publishes_because_the_served_owner_changes() {
    let fixture = Fixture::new("writers-own-cancel");
    let store = init(&fixture);
    let launch = claimed(&store, 10);
    let spawned = spawn(&store, &launch);
    let before = snapshot(&fixture, TASK);
    let owner = store
        .ownership_observe(&spawned.binding.operation, later())
        .unwrap()
        .unwrap();
    store
        .ownership_cancel(
            &owner.request.operation,
            &owner.request.generation,
            owner.revision,
            later(),
        )
        .unwrap();
    let after = snapshot(&fixture, TASK);
    assert_ne!(after.1, before.1, "the served owner changes");
    assert!(after.0 > before.0, "ownership_cancel must publish");
}

#[test]
fn ownership_release_on_a_linked_task_publishes_when_the_served_owner_changes() {
    let fixture = Fixture::new("writers-own-release");
    let store = init(&fixture);
    let launch = claimed(&store, 10);
    let spawned = spawn(&store, &launch);
    let before = snapshot(&fixture, TASK);
    let owner = store
        .ownership_observe(&spawned.binding.operation, later())
        .unwrap()
        .unwrap();
    let proof = ReleaseProof::Terminal {
        evidence: id(60),
        owner_dead: true,
        child: launch.child.clone(),
        exit: ProcessExit::Code(0),
        drain_complete: true,
        containment_complete: true,
        capture: CaptureAudit::Lossless,
    };
    store
        .ownership_release(
            &owner.request.operation,
            &owner.request.generation,
            owner.revision,
            Some(&owner.fence().unwrap()),
            &proof,
            later(),
        )
        .unwrap();
    let after = snapshot(&fixture, TASK);
    assert_ne!(after.1, before.1, "the served owner changes");
    assert!(after.0 > before.0, "ownership_release must publish");
}

#[test]
fn ownership_record_acceptance_on_a_linked_task_publishes_because_the_served_owner_changes() {
    let fixture = Fixture::new("writers-own-accept");
    let store = init(&fixture);
    let launch = claimed(&store, 10);
    let spawned = spawn(&store, &launch);
    let before = snapshot(&fixture, TASK);
    // The ownership revision moves past the lifecycle revision, so the join stops serving
    // the owner.
    store
        .ownership_record_acceptance(&spawned.ownership.fence().unwrap(), later())
        .unwrap();
    let after = snapshot(&fixture, TASK);
    assert_ne!(after.1, before.1, "the served owner changes");
    assert!(
        after.0 > before.0,
        "ownership_record_acceptance must publish"
    );
}
