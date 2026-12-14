#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use hf_domain::ownership::Id;
use hf_domain::resource_ledger::{
    Binding, Error, Fence, MAX_NAMES, Reservation, ResourceNames, Snapshot, State,
};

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
