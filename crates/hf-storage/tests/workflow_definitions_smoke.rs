#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Smoke test of the workflow definition rows; the full suite lives beside it.
mod common;
mod fixture_support;
use fixture_support::{later, world};
use hf_storage::{Change, Put};

#[test]
fn definitions_round_trip_with_exact_lookup_and_case_conflicts() {
    let w = world();
    let outcome = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            assert_eq!(rows.put("a-b", b"2").unwrap(), Put::Inserted);
            assert_eq!(rows.put("a", b"1").unwrap(), Put::Inserted);
            assert_eq!(
                rows.put("A", b"3").unwrap(),
                Put::CaseConflict { stored: "a".into() }
            );
            assert!(rows.get("A").unwrap().is_none());
            assert!(!rows.delete("A").unwrap());
            Ok::<_, ()>(Change::Changed(()))
        })
        .unwrap();
    assert!(outcome.is_ok());
    let unchanged = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            assert!(rows.delete("a").unwrap());
            Ok::<_, ()>(Change::Unchanged(()))
        })
        .unwrap();
    assert!(unchanged.is_ok());
    let names: Vec<String> = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            let names = rows.list().unwrap().into_iter().map(|d| d.name).collect();
            Ok::<_, ()>(Change::Unchanged(names))
        })
        .unwrap()
        .unwrap();
    assert_eq!(names, ["a-b", "a"]);
}
