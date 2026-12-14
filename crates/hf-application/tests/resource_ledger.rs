#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use hf_application::resource_ledger::{self as rules, lookup};
use hf_domain::{
    ownership::Id,
    resource_ledger::{
        Binding, Error, ExecutionEvidence, Fence, MAX_ACTIVE, Outcome, ReleaseEvidence,
        ReleaseQualification, Reservation, ResourceNames, Snapshot, State,
    },
};

fn id(n: usize) -> Id {
    Id::new(format!("{n:032x}")).expect("valid fixture identifier")
}

fn binding(n: usize) -> Binding {
    Binding {
        reservation: id(n),
        owner: id(10_000 + n),
        root: root_id(),
        attempt: id(30_000 + n),
    }
}

fn root_id() -> Id {
    id(20_000)
}

fn names(values: &[&str]) -> ResourceNames {
    ResourceNames::new(values.iter().map(|value| (*value).to_owned()).collect())
        .expect("sorted fixture names")
}

fn empty() -> Snapshot {
    Snapshot::new(root_id(), Vec::new(), 1).unwrap()
}

fn acquire(snapshot: &Snapshot, n: usize, names: &[&str]) -> Snapshot {
    rules::acquire(snapshot, binding(n), self::names(names)).unwrap()
}

fn terminal(row: &Reservation) -> ReleaseEvidence {
    ReleaseEvidence {
        fence: row.fence.clone(),
        qualification: ReleaseQualification::TerminalAttempt {
            binding: row.fence.binding.clone(),
            execution: ExecutionEvidence::VerifiedEnded,
        },
    }
}

#[test]
fn conflicting_waiters_preserve_fifo_while_disjoint_work_bypasses() {
    let state = acquire(&empty(), 1, &["db"]);
    let state = acquire(&state, 2, &["db"]);
    let state = acquire(&state, 3, &["db"]);
    let state = acquire(&state, 4, &["cache"]);
    assert_eq!(
        state.rows().iter().map(|row| row.state).collect::<Vec<_>>(),
        [State::Held, State::Queued, State::Queued, State::Held]
    );

    let released = rules::release(&state, &terminal(&state.rows()[0])).unwrap();
    assert_eq!(released.outcome, Outcome::Released);
    assert_eq!(released.snapshot.rows()[0].fence.binding.reservation, id(2));
    assert_eq!(released.snapshot.rows()[0].state, State::Held);
    assert_eq!(released.snapshot.rows()[1].state, State::Queued);
    assert_eq!(released.snapshot.rows()[2].fence.binding.reservation, id(4));
    assert_eq!(released.snapshot.rows()[2].state, State::Held);
}

#[test]
fn multi_name_waiter_is_granted_atomically_after_every_conflict_clears() {
    let state = acquire(&empty(), 1, &["left"]);
    let state = acquire(&state, 2, &["right"]);
    let state = acquire(&state, 3, &["left", "right"]);
    assert_eq!(state.rows()[2].state, State::Queued);

    let after_left = rules::release(&state, &terminal(&state.rows()[0]))
        .unwrap()
        .snapshot;
    assert_eq!(after_left.rows()[0].fence.binding.reservation, id(2));
    assert_eq!(after_left.rows()[0].state, State::Held);
    assert_eq!(after_left.rows()[1].fence.binding.reservation, id(3));
    assert_eq!(after_left.rows()[1].state, State::Queued);

    let after_right = rules::release(&after_left, &terminal(&after_left.rows()[0]))
        .unwrap()
        .snapshot;
    assert_eq!(after_right.rows().len(), 1);
    assert_eq!(after_right.rows()[0].fence.binding.reservation, id(3));
    assert_eq!(after_right.rows()[0].state, State::Held);
    assert_eq!(after_right.rows()[0].names.as_slice(), &["left", "right"]);
}

#[test]
fn duplicate_occupied_id_refuses_and_exact_lookup_does_not_match_other_binding() {
    let state = acquire(&empty(), 1, &["db"]);
    let mut conflicting_binding = binding(1);
    conflicting_binding.owner = id(88);
    assert_eq!(
        rules::acquire(&state, conflicting_binding.clone(), names(&["other"])),
        Err(Error::DuplicateId)
    );
    assert!(lookup(&state, &binding(1)).is_some());
    assert!(lookup(&state, &conflicting_binding).is_none());
    assert_eq!(state.rows().len(), 1);
    assert_eq!(state.next_sequence(), 2);

    let mut wrong_root = binding(2);
    wrong_root.root = id(777);
    assert_eq!(
        rules::acquire(&state, wrong_root, names(&["other"])),
        Err(Error::RootMismatch)
    );
    assert_eq!(state.rows().len(), 1);
}

#[test]
fn final_poll_withdrawal_removes_only_still_queued_rows_and_keeps_a_new_grant() {
    let state = acquire(&empty(), 1, &["db"]);
    let state = acquire(&state, 2, &["db"]);
    let state = acquire(&state, 3, &["db"]);
    let withdrawn = rules::withdraw(&state, &state.rows()[1].fence).unwrap();
    assert_eq!(withdrawn.outcome, Outcome::Withdrawn);
    assert_eq!(withdrawn.snapshot.rows().len(), 2);
    assert_eq!(
        withdrawn.snapshot.rows()[1].fence.binding.reservation,
        id(3)
    );
    assert_eq!(withdrawn.snapshot.rows()[1].state, State::Queued);

    let queued = Reservation {
        fence: Fence {
            binding: binding(9),
            sequence: 1,
            revision: 1,
        },
        names: names(&["free"]),
        state: State::Queued,
    };
    let final_poll = Snapshot::new(root_id(), vec![queued.clone()], 2).unwrap();
    let raced = rules::withdraw(&final_poll, &queued.fence).unwrap();
    assert_eq!(raced.outcome, Outcome::RacedToHeld);
    assert_eq!(raced.snapshot.rows().len(), 1);
    assert_eq!(raced.snapshot.rows()[0].state, State::Held);
    assert_eq!(raced.snapshot.rows()[0].fence.revision, 2);
}

#[test]
fn release_requires_exact_live_fence_and_qualified_evidence() {
    let state = acquire(&empty(), 1, &["db"]);
    let held = &state.rows()[0];

    for qualification in [
        ReleaseQualification::Unknown,
        ReleaseQualification::Surviving,
        ReleaseQualification::TerminalAttempt {
            binding: {
                let mut wrong = held.fence.binding.clone();
                wrong.owner = id(99);
                wrong
            },
            execution: ExecutionEvidence::VerifiedEnded,
        },
        ReleaseQualification::TerminalAttempt {
            binding: held.fence.binding.clone(),
            execution: ExecutionEvidence::Unknown,
        },
        ReleaseQualification::TerminalAttempt {
            binding: held.fence.binding.clone(),
            execution: ExecutionEvidence::Surviving,
        },
        ReleaseQualification::NeverStartedQueued,
    ] {
        let result = rules::release(
            &state,
            &ReleaseEvidence {
                fence: held.fence.clone(),
                qualification,
            },
        )
        .unwrap();
        assert_eq!(result.outcome, Outcome::Retained);
        assert_eq!(result.snapshot, state);
    }

    let mut stale_revision = held.fence.clone();
    stale_revision.revision += 1;
    let result = rules::release(
        &state,
        &ReleaseEvidence {
            fence: stale_revision,
            qualification: terminal(held).qualification,
        },
    )
    .unwrap();
    assert_eq!(result.outcome, Outcome::Stale);
    let mut stale_sequence = held.fence.clone();
    stale_sequence.sequence += 1;
    let result = rules::release(
        &state,
        &ReleaseEvidence {
            fence: stale_sequence,
            qualification: terminal(held).qualification,
        },
    )
    .unwrap();
    assert_eq!(result.outcome, Outcome::Stale);
    let mut absent = held.fence.clone();
    absent.binding.reservation = id(99);
    let result = rules::release(
        &state,
        &ReleaseEvidence {
            fence: absent,
            qualification: terminal(held).qualification,
        },
    )
    .unwrap();
    assert_eq!(result.outcome, Outcome::Absent);
    assert_eq!(result.snapshot, state);

    let released = rules::release(&state, &terminal(held)).unwrap();
    assert_eq!(released.outcome, Outcome::Released);
    assert!(released.snapshot.rows().is_empty());
}

#[test]
fn never_started_release_is_queued_only_and_revision_exhaustion_is_atomic() {
    let queued = Reservation {
        fence: Fence {
            binding: binding(1),
            sequence: 1,
            revision: 1,
        },
        names: names(&["db"]),
        state: State::Queued,
    };
    let state = Snapshot::new(root_id(), vec![queued.clone()], 2).unwrap();
    let released = rules::release(
        &state,
        &ReleaseEvidence {
            fence: queued.fence.clone(),
            qualification: ReleaseQualification::NeverStartedQueued,
        },
    )
    .unwrap();
    assert_eq!(released.outcome, Outcome::Released);
    assert!(released.snapshot.rows().is_empty());

    let at_limit = Reservation {
        fence: Fence {
            revision: u64::MAX,
            ..queued.fence
        },
        ..queued
    };
    let exhausted = Snapshot::new(root_id(), vec![at_limit], 2).unwrap();
    assert_eq!(rules::grant(&exhausted), Err(Error::RevisionExhausted));
    assert_eq!(exhausted.rows()[0].fence.revision, u64::MAX);
    assert_eq!(exhausted.rows()[0].state, State::Queued);
}

#[test]
fn sequence_exhaustion_and_capacity_refuse_without_evicting_existing_rows() {
    let max_sequence = Snapshot::new(root_id(), Vec::new(), u64::MAX).unwrap();
    assert_eq!(
        rules::acquire(&max_sequence, binding(1), names(&["db"])),
        Err(Error::SequenceExhausted)
    );

    let rows = (1..=MAX_ACTIVE)
        .map(|sequence| Reservation {
            fence: Fence {
                binding: binding(sequence),
                sequence: sequence as u64,
                revision: 1,
            },
            names: names(&["db"]),
            state: State::Queued,
        })
        .collect();
    let full = Snapshot::new(root_id(), rows, MAX_ACTIVE as u64 + 1).unwrap();
    let refused = rules::acquire(&full, binding(MAX_ACTIVE + 1), names(&["other"]));
    assert_eq!(refused, Err(Error::ActiveLimit));
    assert_eq!(full.rows().len(), MAX_ACTIVE);
    assert_eq!(full.next_sequence(), MAX_ACTIVE as u64 + 1);
    assert_eq!(full.rows()[0].fence.binding.reservation, id(1));
    assert_eq!(
        full.rows()[MAX_ACTIVE - 1].fence.binding.reservation,
        id(MAX_ACTIVE)
    );
}
