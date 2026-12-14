//! Pure transition plans; the future adapter commits a complete plan atomically.
use hf_domain::resource_ledger::{
    Binding, Error, ExecutionEvidence, Fence, MAX_ACTIVE, Outcome, ReleaseEvidence,
    ReleaseQualification, Reservation, ResourceNames, Snapshot, State, Transition,
};
use std::collections::BTreeSet;

pub fn acquire(
    snapshot: &Snapshot,
    binding: Binding,
    names: ResourceNames,
) -> Result<Snapshot, Error> {
    if binding.root != *snapshot.root() {
        return Err(Error::RootMismatch);
    }
    if snapshot
        .rows()
        .iter()
        .any(|row| row.fence.binding.reservation == binding.reservation)
    {
        return Err(Error::DuplicateId);
    }
    if snapshot.rows().len() == MAX_ACTIVE {
        return Err(Error::ActiveLimit);
    }
    let next = snapshot
        .next_sequence()
        .checked_add(1)
        .ok_or(Error::SequenceExhausted)?;
    let mut rows = snapshot.rows().to_vec();
    rows.push(Reservation {
        fence: Fence {
            binding,
            sequence: snapshot.next_sequence(),
            revision: 1,
        },
        names,
        state: State::Queued,
    });
    grant(&Snapshot::new(snapshot.root().clone(), rows, next)?)
}

/// Plans all possible grants in insertion order, preserving overlapping waiters.
pub fn grant(snapshot: &Snapshot) -> Result<Snapshot, Error> {
    let mut unavailable = BTreeSet::new();
    for row in snapshot
        .rows()
        .iter()
        .filter(|row| row.state == State::Held)
    {
        unavailable.extend(row.names.as_slice().iter().map(String::as_str));
    }
    let mut grants = Vec::new();
    for (index, row) in snapshot.rows().iter().enumerate() {
        if row.state == State::Held {
            continue;
        }
        let blocked = row
            .names
            .as_slice()
            .iter()
            .any(|name| unavailable.contains(name.as_str()));
        if !blocked {
            let revision = row
                .fence
                .revision
                .checked_add(1)
                .ok_or(Error::RevisionExhausted)?;
            grants.push((index, revision));
        }
        unavailable.extend(row.names.as_slice().iter().map(String::as_str));
    }
    let mut rows = snapshot.rows().to_vec();
    for (index, revision) in grants {
        rows[index].fence.revision = revision;
        rows[index].state = State::Held;
    }
    Snapshot::new(snapshot.root().clone(), rows, snapshot.next_sequence())
}

fn locate(snapshot: &Snapshot, fence: &Fence) -> Result<usize, Outcome> {
    let index = snapshot
        .rows()
        .iter()
        .position(|row| row.fence.binding.reservation == fence.binding.reservation)
        .ok_or(Outcome::Absent)?;
    if snapshot.rows()[index].fence != *fence {
        return Err(Outcome::Stale);
    }
    Ok(index)
}

fn unchanged(snapshot: &Snapshot, outcome: Outcome) -> Transition {
    Transition {
        snapshot: snapshot.clone(),
        outcome,
    }
}

fn locate_poll(snapshot: &Snapshot, fence: &Fence) -> Result<usize, Outcome> {
    match locate(snapshot, fence) {
        Err(Outcome::Stale) => snapshot
            .rows()
            .iter()
            .position(|row| {
                row.fence.binding == fence.binding
                    && row.fence.sequence == fence.sequence
                    && row.state == State::Held
                    && fence.revision > 0
                    && fence.revision.checked_add(1) == Some(row.fence.revision)
            })
            .ok_or(Outcome::Stale),
        result => result,
    }
}

/// A final queue poll grants first. Its own grant may advance the revision;
/// that exact raced-to-held row is retained and returned in the new snapshot.
/// A single prior grant revision is accepted only for retaining a held row.
/// Removing a queued row does not run a second grant pass.
pub fn withdraw(snapshot: &Snapshot, fence: &Fence) -> Result<Transition, Error> {
    let index = match locate_poll(snapshot, fence) {
        Ok(index) => index,
        Err(outcome) => return Ok(unchanged(snapshot, outcome)),
    };
    let granted = grant(snapshot)?;
    if granted.rows()[index].state == State::Held {
        return Ok(Transition {
            snapshot: granted,
            outcome: Outcome::RacedToHeld,
        });
    }
    let mut rows = granted.rows().to_vec();
    rows.remove(index);
    let remaining = Snapshot::new(granted.root().clone(), rows, granted.next_sequence())?;
    Ok(Transition {
        snapshot: remaining,
        outcome: Outcome::Withdrawn,
    })
}

fn qualified(row: &Reservation, evidence: &ReleaseEvidence) -> bool {
    match &evidence.qualification {
        ReleaseQualification::TerminalAttempt { binding, execution } => {
            *binding == row.fence.binding && *execution == ExecutionEvidence::VerifiedEnded
        }
        ReleaseQualification::NeverStartedQueued => row.state == State::Queued,
        ReleaseQualification::Surviving | ReleaseQualification::Unknown => false,
    }
}

pub fn release(snapshot: &Snapshot, evidence: &ReleaseEvidence) -> Result<Transition, Error> {
    let index = match locate(snapshot, &evidence.fence) {
        Ok(index) => index,
        Err(outcome) => return Ok(unchanged(snapshot, outcome)),
    };
    if !qualified(&snapshot.rows()[index], evidence) {
        return Ok(unchanged(snapshot, Outcome::Retained));
    }
    let mut rows = snapshot.rows().to_vec();
    rows.remove(index);
    let remaining = Snapshot::new(snapshot.root().clone(), rows, snapshot.next_sequence())?;
    Ok(Transition {
        snapshot: grant(&remaining)?,
        outcome: Outcome::Released,
    })
}

/// An uncertain-commit lookup proves only the recorded row under exact binding.
/// Absence supplies no authority to retry enqueue or start execution.
pub fn lookup<'a>(snapshot: &'a Snapshot, binding: &Binding) -> Option<&'a Reservation> {
    snapshot
        .rows()
        .iter()
        .find(|row| row.fence.binding == *binding)
}
