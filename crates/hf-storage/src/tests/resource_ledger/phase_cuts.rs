use super::actor::{AFTER, Actor, BEFORE, OPERATION_BUDGET, POST_COMMIT_MARGIN, PRE_COMMIT_BUDGET};
use super::*;
use hf_domain::resource_ledger::State;
use std::thread;

#[test]
fn post_commit_create_loss_is_unknown_and_exact_lookup_recovers_without_retry() {
    let _guard = crate::tests::fixture_guard();
    let (fixture, store) = Fixture::create();
    let binding = binding(&store, 71, 72, 73);
    drop(store);

    let mut actor = Actor::spawn(fixture.path(), "acquire", AFTER, OPERATION_BUDGET);
    actor.wait_for(&format!("STAGE:{AFTER}"));
    thread::sleep(OPERATION_BUDGET + POST_COMMIT_MARGIN);
    actor.release();
    assert_eq!(
        actor.outcome(),
        "HF_RESOURCE_OUTCOME:Err(CommitOutcomeUnknown)"
    );

    let reopened = fixture.open().unwrap();
    let committed = reopened
        .resource_lookup(&binding, deadline())
        .unwrap()
        .unwrap();
    assert_eq!((committed.fence.sequence, committed.fence.revision), (1, 2));
    let state = reopened.resource_grant(deadline()).unwrap();
    assert_eq!(state.rows().len(), 1);
    assert_eq!(state.next_sequence(), 2);
}

#[test]
fn post_commit_release_loss_is_unknown_and_observation_sees_one_atomic_grant() {
    let _guard = crate::tests::fixture_guard();
    let (fixture, store) = Fixture::create();
    let holder_binding = binding(&store, 71, 72, 73);
    let waiter = binding(&store, 74, 75, 76);
    let holder = store
        .resource_acquire(&holder_binding, &names(&["db"]), deadline())
        .unwrap();
    let queued = store
        .resource_acquire(&waiter, &names(&["db"]), deadline())
        .unwrap();
    assert_eq!(queued.state, State::Queued);
    drop(store);

    let mut actor = Actor::spawn(fixture.path(), "release", AFTER, OPERATION_BUDGET);
    actor.wait_for(&format!("STAGE:{AFTER}"));
    thread::sleep(OPERATION_BUDGET + POST_COMMIT_MARGIN);
    actor.release();
    assert_eq!(
        actor.outcome(),
        "HF_RESOURCE_OUTCOME:Err(CommitOutcomeUnknown)"
    );

    let reopened = fixture.open().unwrap();
    assert!(
        reopened
            .resource_lookup(&holder_binding, deadline())
            .unwrap()
            .is_none()
    );
    let promoted = reopened
        .resource_lookup(&waiter, deadline())
        .unwrap()
        .unwrap();
    assert_eq!((promoted.fence.sequence, promoted.fence.revision), (2, 2));
    assert_eq!(promoted.state, State::Held);
    assert_eq!(reopened.resource_grant(deadline()).unwrap().rows().len(), 1);
    assert_eq!(holder.fence.revision, 2);
}

#[test]
fn pre_commit_expiry_rolls_back_and_is_not_confused_with_an_unknown_commit() {
    let _guard = crate::tests::fixture_guard();
    let (fixture, store) = Fixture::create();
    let binding = binding(&store, 71, 72, 73);
    drop(store);

    let mut actor = Actor::spawn(fixture.path(), "acquire", BEFORE, PRE_COMMIT_BUDGET);
    actor.wait_for(&format!("STAGE:{BEFORE}"));
    thread::sleep(PRE_COMMIT_BUDGET + POST_COMMIT_MARGIN);
    actor.release();
    assert_eq!(actor.outcome(), "HF_RESOURCE_OUTCOME:Err(DeadlineExceeded)");

    let reopened = fixture.open().unwrap();
    assert!(
        reopened
            .resource_lookup(&binding, deadline())
            .unwrap()
            .is_none()
    );
    let empty = reopened.resource_grant(deadline()).unwrap();
    assert!(empty.rows().is_empty());
    assert_eq!(empty.next_sequence(), 1);
}
