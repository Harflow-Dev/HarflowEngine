use super::fixture::terminal;
use super::*;
use crate::Error;
use hf_domain::resource_ledger::{Outcome, State};

#[test]
fn queue_sequence_and_exact_lookup_survive_reopen() {
    let _guard = crate::tests::fixture_guard();
    let (fixture, store) = Fixture::create();
    let holder = binding(&store, 1, 11, 21);
    let wide_waiter = binding(&store, 2, 12, 22);
    let later_b = binding(&store, 3, 13, 23);
    let disjoint = binding(&store, 4, 14, 24);

    let first = store
        .resource_acquire(&holder, &names(&["a"]), deadline())
        .unwrap();
    assert!(matches!(
        store.resource_acquire(&holder, &names(&["a"]), deadline()),
        Err(Error::ResourceLedger(
            hf_domain::resource_ledger::Error::DuplicateId
        ))
    ));
    let second = store
        .resource_acquire(&wide_waiter, &names(&["a", "b"]), deadline())
        .unwrap();
    let third = store
        .resource_acquire(&later_b, &names(&["b"]), deadline())
        .unwrap();
    let fourth = store
        .resource_acquire(&disjoint, &names(&["c"]), deadline())
        .unwrap();
    assert_eq!((first.fence.sequence, first.state), (1, State::Held));
    assert_eq!((second.fence.sequence, second.state), (2, State::Queued));
    assert_eq!((third.fence.sequence, third.state), (3, State::Queued));
    assert_eq!((fourth.fence.sequence, fourth.state), (4, State::Held));
    drop(store);

    let reopened = fixture.open().unwrap();
    let recovered = reopened
        .resource_lookup(&wide_waiter, deadline())
        .unwrap()
        .unwrap();
    assert_eq!(recovered, second);
    let mut wrong_owner = wide_waiter.clone();
    wrong_owner.owner = id(888);
    assert!(
        reopened
            .resource_lookup(&wrong_owner, deadline())
            .unwrap()
            .is_none()
    );
    let mut wrong_attempt = wide_waiter.clone();
    wrong_attempt.attempt = id(889);
    assert!(
        reopened
            .resource_lookup(&wrong_attempt, deadline())
            .unwrap()
            .is_none()
    );
    let snapshot = reopened.resource_grant(deadline()).unwrap();
    assert_eq!(snapshot.next_sequence(), 5);
    assert_eq!(
        snapshot
            .rows()
            .iter()
            .map(|row| row.state)
            .collect::<Vec<_>>(),
        [State::Held, State::Queued, State::Queued, State::Held]
    );
}

#[test]
fn release_requires_an_exact_fence_and_unknown_or_false_evidence_retains() {
    let _guard = crate::tests::fixture_guard();
    let (_fixture, store) = Fixture::create();
    let holder = binding(&store, 1, 11, 21);
    let first = store
        .resource_acquire(&holder, &names(&["a"]), deadline())
        .unwrap();
    let stale = terminal(&holder, first.fence.sequence, first.fence.revision + 1);
    let refused = store.resource_release(&stale, deadline()).unwrap();
    assert_eq!(refused.outcome, Outcome::Stale);
    assert_eq!(
        store.resource_lookup(&holder, deadline()).unwrap(),
        Some(first.clone())
    );
    let unknown = hf_domain::resource_ledger::ReleaseEvidence {
        fence: first.fence.clone(),
        qualification: hf_domain::resource_ledger::ReleaseQualification::Unknown,
    };
    assert_eq!(
        store
            .resource_release(&unknown, deadline())
            .unwrap()
            .outcome,
        Outcome::Retained
    );
    let surviving = hf_domain::resource_ledger::ReleaseEvidence {
        fence: first.fence.clone(),
        qualification: hf_domain::resource_ledger::ReleaseQualification::TerminalAttempt {
            binding: holder.clone(),
            execution: hf_domain::resource_ledger::ExecutionEvidence::Surviving,
        },
    };
    assert_eq!(
        store
            .resource_release(&surviving, deadline())
            .unwrap()
            .outcome,
        Outcome::Retained
    );
    let mut mismatched_owner = holder.clone();
    mismatched_owner.owner = id(999);
    let mismatched = hf_domain::resource_ledger::ReleaseEvidence {
        fence: first.fence.clone(),
        qualification: hf_domain::resource_ledger::ReleaseQualification::TerminalAttempt {
            binding: mismatched_owner,
            execution: hf_domain::resource_ledger::ExecutionEvidence::VerifiedEnded,
        },
    };
    assert_eq!(
        store
            .resource_release(&mismatched, deadline())
            .unwrap()
            .outcome,
        Outcome::Retained
    );
    let released = store
        .resource_release(
            &terminal(&holder, first.fence.sequence, first.fence.revision),
            deadline(),
        )
        .unwrap();
    assert_eq!(released.outcome, Outcome::Released);
    assert!(released.snapshot.rows().is_empty());
}

#[test]
fn release_grants_the_earliest_overlapping_multiname_waiter_as_a_unit() {
    let _guard = crate::tests::fixture_guard();
    let (_fixture, store) = Fixture::create();
    let holder = binding(&store, 1, 11, 21);
    let wide_waiter = binding(&store, 2, 12, 22);
    let later_b = binding(&store, 3, 13, 23);
    let first = store
        .resource_acquire(&holder, &names(&["a"]), deadline())
        .unwrap();
    let wide = store
        .resource_acquire(&wide_waiter, &names(&["a", "b"]), deadline())
        .unwrap();
    let later = store
        .resource_acquire(&later_b, &names(&["b"]), deadline())
        .unwrap();
    assert_eq!(wide.state, State::Queued);
    assert_eq!(later.state, State::Queued);

    let granted_wide = store
        .resource_release(
            &terminal(&holder, first.fence.sequence, first.fence.revision),
            deadline(),
        )
        .unwrap();
    assert_eq!(granted_wide.snapshot.rows()[0].fence.binding, wide_waiter);
    assert_eq!(granted_wide.snapshot.rows()[0].state, State::Held);
    assert_eq!(
        granted_wide.snapshot.rows()[0].names.as_slice(),
        &["a", "b"]
    );
    assert_eq!(granted_wide.snapshot.rows()[1].fence.binding, later_b);
    assert_eq!(granted_wide.snapshot.rows()[1].state, State::Queued);

    let granted_later = store
        .resource_release(
            &terminal(&wide_waiter, wide.fence.sequence, wide.fence.revision + 1),
            deadline(),
        )
        .unwrap();
    assert_eq!(granted_later.snapshot.rows()[0].fence.binding, later_b);
    assert_eq!(granted_later.snapshot.rows()[0].state, State::Held);
    assert_eq!(granted_later.snapshot.rows()[0].names.as_slice(), &["b"]);

    let following = store
        .resource_acquire(&binding(&store, 4, 14, 24), &names(&["c"]), deadline())
        .unwrap();
    assert_eq!(following.fence.sequence, 4);
    assert_eq!(following.state, State::Held);
}

#[test]
fn final_withdrawal_poll_retains_a_waiter_granted_by_the_pre_poll_pass() {
    let _guard = crate::tests::fixture_guard();
    let (_fixture, store) = Fixture::create();
    let holder = binding(&store, 1, 11, 21);
    let waiter = binding(&store, 2, 12, 22);
    let first = store
        .resource_acquire(&holder, &names(&["db"]), deadline())
        .unwrap();
    let queued = store
        .resource_acquire(&waiter, &names(&["db"]), deadline())
        .unwrap();
    assert_eq!(queued.state, State::Queued);

    store
        .resource_release(
            &terminal(&holder, first.fence.sequence, first.fence.revision),
            deadline(),
        )
        .unwrap();
    let raced = store.resource_withdraw(&queued.fence, deadline()).unwrap();
    assert_eq!(raced.outcome, Outcome::RacedToHeld);
    assert_eq!(raced.snapshot.rows().len(), 1);
    assert_eq!(raced.snapshot.rows()[0].fence.binding, waiter);
    assert_eq!(raced.snapshot.rows()[0].state, State::Held);
    assert_eq!(
        store.resource_lookup(&waiter, deadline()).unwrap(),
        Some(raced.snapshot.rows()[0].clone())
    );
}
