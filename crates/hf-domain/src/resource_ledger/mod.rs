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
    /// Canonical Store identity generation, shared by reservations in that store.
    /// This is not a task or workflow root identifier.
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
    /// `root` is the canonical Store identity generation, including for empty ledgers.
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

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

    use super::{Binding, Error, Fence, MAX_NAMES, Reservation, ResourceNames, Snapshot, State};
    use crate::ownership::Id;

    fn root() -> Id {
        Id::new("f".repeat(32)).expect("valid root identifier")
    }

    #[test]
    fn resource_names_require_a_bounded_sorted_unique_valid_set() {
        assert_eq!(ResourceNames::new(Vec::new()), Err(Error::InvalidNames));
        assert_eq!(
            ResourceNames::new(vec!["db".into(), "db".into()]),
            Err(Error::InvalidNames)
        );
        assert_eq!(
            ResourceNames::new(vec!["z".into(), "a".into()]),
            Err(Error::InvalidNames)
        );
        for invalid in ["Upper", "-prefix", "a/../b", "a ", "é", &"a".repeat(65)] {
            assert_eq!(
                ResourceNames::new(vec![invalid.to_owned()]),
                Err(Error::InvalidNames),
                "accepted invalid resource name {invalid:?}"
            );
        }

        let accepted = ResourceNames::new(vec![
            "a".to_owned(),
            "db:primary-1".to_owned(),
            "z".repeat(64),
        ])
        .expect("valid sorted resource names");
        assert_eq!(accepted.as_slice().len(), 3);
        let at_limit = (0..MAX_NAMES).map(|index| format!("r{index:02}")).collect();
        assert!(ResourceNames::new(at_limit).is_ok());
        let over_limit = (0..=MAX_NAMES)
            .map(|index| format!("r{index:02}"))
            .collect();
        assert_eq!(ResourceNames::new(over_limit), Err(Error::InvalidNames));
    }

    #[test]
    fn snapshots_reject_non_monotonic_or_duplicate_active_authority() {
        assert_eq!(
            Snapshot::new(root(), Vec::new(), 0),
            Err(Error::InvalidSnapshot)
        );

        // Empty snapshots still carry the next durable sequence; accepting zero
        // would make the first issued fence indistinguishable from an invalid one.
        assert_eq!(
            Snapshot::new(root(), Vec::new(), 1)
                .unwrap()
                .next_sequence(),
            1
        );

        let row = |reservation, sequence, root: Id, name: &str| Reservation {
            fence: Fence {
                binding: Binding {
                    reservation: Id::new(format!("{reservation:032x}")).unwrap(),
                    owner: Id::new("1".repeat(32)).unwrap(),
                    root,
                    attempt: Id::new("2".repeat(32)).unwrap(),
                },
                sequence,
                revision: 1,
            },
            names: ResourceNames::new(vec![name.to_owned()]).unwrap(),
            state: State::Held,
        };
        let first = row(1, 1, root(), "db");
        let duplicate_id = row(1, 2, root(), "cache");
        assert_eq!(
            Snapshot::new(root(), vec![first.clone(), duplicate_id], 3),
            Err(Error::InvalidSnapshot)
        );
        let overlap = row(2, 2, root(), "db");
        assert_eq!(
            Snapshot::new(root(), vec![first, overlap], 3),
            Err(Error::InvalidSnapshot)
        );
        let wrong_root = row(3, 1, Id::new("3".repeat(32)).unwrap(), "db");
        assert_eq!(
            Snapshot::new(root(), vec![wrong_root], 2),
            Err(Error::RootMismatch)
        );
    }
}
