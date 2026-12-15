use super::*;
use crate::Error;
use hf_domain::resource_ledger::{ResourceNames, State};

#[test]
fn store_generation_is_required_for_empty_and_populated_ledgers() {
    let _guard = crate::tests::fixture_guard();
    let (first_fixture, first_store) = Fixture::create();
    let mut foreign = binding(&first_store, 1, 11, 21);
    foreign.root = id(9876);
    assert!(matches!(
        first_store.resource_acquire(&foreign, &names(&["db"]), deadline()),
        Err(Error::ResourceLedger(
            hf_domain::resource_ledger::Error::RootMismatch
        ))
    ));

    let own = binding(&first_store, 2, 12, 22);
    let first = first_store
        .resource_acquire(&own, &names(&["db"]), deadline())
        .unwrap();
    let second_owner = binding(&first_store, 3, 13, 23);
    let waiting = first_store
        .resource_acquire(&second_owner, &names(&["db"]), deadline())
        .unwrap();
    assert_eq!(waiting.state, State::Queued);
    let mut foreign_fence = first.fence.clone();
    foreign_fence.binding.root = id(9876);
    assert!(matches!(
        first_store.resource_withdraw(&foreign_fence, deadline()),
        Err(Error::ResourceLedger(
            hf_domain::resource_ledger::Error::RootMismatch
        ))
    ));
    drop(first_store);

    let (second_fixture, second_store) = Fixture::create();
    let cross_generation = binding(&second_store, 9, 19, 29);
    let reopened = first_fixture.open().unwrap();
    assert_ne!(cross_generation.root, own.root);
    assert!(matches!(
        reopened.resource_acquire(&cross_generation, &names(&["other"]), deadline()),
        Err(Error::ResourceLedger(
            hf_domain::resource_ledger::Error::RootMismatch
        ))
    ));
    assert_eq!(
        reopened.resource_lookup(&own, deadline()).unwrap(),
        Some(first)
    );
    drop(reopened);
    drop(second_store);
    drop(second_fixture);
}

#[test]
fn malformed_encoded_names_and_overlong_payload_refuse_without_repair() {
    let _guard = crate::tests::fixture_guard();
    let (fixture, store) = Fixture::create();
    let binding = binding(&store, 1, 11, 21);
    store
        .resource_acquire(&binding, &names(&["a", "b"]), deadline())
        .unwrap();
    drop(store);

    let db = crate::tests::raw_connection(fixture.path().join("store.sqlite3"));
    db.execute("UPDATE resource_reservations SET names=?1", ["b\na"])
        .unwrap();
    drop(db);
    let damaged = fixture.open().unwrap();
    assert!(matches!(
        damaged.resource_lookup(&binding, deadline()),
        Err(Error::MalformedResourceLedger)
    ));
    drop(damaged);

    let db = crate::tests::raw_connection(fixture.path().join("store.sqlite3"));
    db.execute_batch("PRAGMA ignore_check_constraints=ON;")
        .unwrap();
    let oversize = "x".repeat(1040);
    db.execute("UPDATE resource_reservations SET names=?1", [oversize])
        .unwrap();
    drop(db);
    let damaged = fixture.open().unwrap();
    assert!(matches!(
        damaged.resource_lookup(&binding, deadline()),
        Err(Error::MalformedResourceLedger)
    ));
}

#[test]
fn the_longest_valid_multi_name_request_fits_the_pinned_encoding_bound() {
    let _guard = crate::tests::fixture_guard();
    let (fixture, store) = Fixture::create();
    let binding = binding(&store, 1, 11, 21);
    let names = (0..16)
        .map(|index| format!("{index:02}{}", "x".repeat(62)))
        .collect::<Vec<_>>();
    let typed = ResourceNames::new(names).unwrap();
    let row = store
        .resource_acquire(&binding, &typed, deadline())
        .unwrap();
    assert_eq!(row.names.as_slice().len(), 16);

    let db = crate::tests::raw_connection(fixture.path().join("store.sqlite3"));
    let encoded_length: i64 = db
        .query_row(
            "SELECT length(CAST(names AS BLOB)) FROM resource_reservations WHERE reservation=?1",
            [binding.reservation.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(encoded_length, 1039);
    drop(db);
}
