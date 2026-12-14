//! Bounded capacity-one reservation values. No execution authority is conferred.
use crate::ownership::Id;
use crate::workflow::name::is_resource_name;
use std::collections::BTreeSet;

pub const MAX_ACTIVE: usize = 4096;
pub const MAX_NAMES: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidNames,
    InvalidSnapshot,
    ActiveLimit,
    DuplicateId,
    SequenceExhausted,
    RevisionExhausted,
    RootMismatch,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceNames(Vec<String>);

impl ResourceNames {
    /// Accepts already sorted, unique names; never silently changes identity.
    pub fn new(names: Vec<String>) -> Result<Self, Error> {
        if names.is_empty()
            || names.len() > MAX_NAMES
            || names.iter().any(|name| !is_resource_name(name))
            || names.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(Error::InvalidNames);
        }
        Ok(Self(names))
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.0
            .iter()
            .any(|name| other.0.binary_search(name).is_ok())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Binding {
    pub reservation: Id,
    pub owner: Id,
    pub root: Id,
    pub attempt: Id,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Fence {
    pub binding: Binding,
    pub sequence: u64,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Queued,
    Held,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reservation {
    pub fence: Fence,
    pub names: ResourceNames,
    pub state: State,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    root: Id,
    rows: Vec<Reservation>,
    next_sequence: u64,
}

impl Snapshot {
    /// The adapter must supply every active row and the durable next sequence
    /// from one transaction. Completeness cannot be established by pure values.
    pub fn new(root: Id, rows: Vec<Reservation>, next_sequence: u64) -> Result<Self, Error> {
        if rows.len() > MAX_ACTIVE || next_sequence == 0 {
            return Err(Error::InvalidSnapshot);
        }
        let mut occupied_ids = BTreeSet::new();
        let mut held_names = BTreeSet::new();
        for (index, row) in rows.iter().enumerate() {
            if row.fence.binding.root != root {
                return Err(Error::RootMismatch);
            }
            if row.fence.sequence == 0
                || row.fence.sequence >= next_sequence
                || row.fence.revision == 0
                || (index > 0 && rows[index - 1].fence.sequence >= row.fence.sequence)
                || !occupied_ids.insert(row.fence.binding.reservation.as_str())
            {
                return Err(Error::InvalidSnapshot);
            }
            if row.state == State::Held {
                for name in row.names.as_slice() {
                    if !held_names.insert(name.as_str()) {
                        return Err(Error::InvalidSnapshot);
                    }
                }
            }
        }
        Ok(Self {
            root,
            rows,
            next_sequence,
        })
    }

    pub fn rows(&self) -> &[Reservation] {
        &self.rows
    }
    pub fn root(&self) -> &Id {
        &self.root
    }
    pub fn next_sequence(&self) -> u64 {
        self.next_sequence
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionEvidence {
    VerifiedEnded,
    Surviving,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReleaseQualification {
    /// Supplied only after exact owning-attempt reconciliation resolves all
    /// execution and supervision obligations. A terminal status is insufficient.
    TerminalAttempt {
        binding: Binding,
        execution: ExecutionEvidence,
    },
    NeverStartedQueued,
    Surviving,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseEvidence {
    pub fence: Fence,
    pub qualification: ReleaseQualification,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Withdrawn,
    RacedToHeld,
    Released,
    Absent,
    Stale,
    Retained,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Transition {
    pub snapshot: Snapshot,
    pub outcome: Outcome,
}

/// A future commit adapter must never convert uncertainty into a grant or retry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommitOutcome<T> {
    Committed(T),
    CommitOutcomeUnknown,
}
