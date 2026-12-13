#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `Store::register_artifact` admission guard: it runs inside the write transaction after the
//! task and header admission and before the duplicate lookup, sees the transaction's own
//! view, and a refusal rolls back the item, the manifest revision and the publication.
mod artifact_writer_support;
mod common;
mod fixture_support;
mod task_writer_support;
use artifact_writer_support::{
    added, item, items, manifest, refused, register_guarded, state, usual,
};
use fixture_support::{A, B, C, later, tid, world};
use hf_storage::{Error, Registered, Registrant};
use std::cell::Cell;
use task_writer_support::{create, process, put, running};

const CALLER: Registrant = Registrant::Caller;

fn refuse(_: &hf_storage::TaskSnapshot<'_>) -> hf_storage::Result<()> {
    Err(Error::AdmissionRefused)
}

#[test]
fn a_refusing_guard_rolls_back_the_item_the_revision_and_the_publication() {
    let w = world();
    put(&w, &running(A));
    // No manifest yet: a refusal must not create one either.
    refused(
        &w,
        A,
        || register_guarded(&w, A, &item("a", "/p/a"), CALLER, &refuse),
        |e| matches!(e, Error::AdmissionRefused),
    );
    assert_eq!(manifest(&w, A), "NONE");
    added(&w, A, &item("first", "/p/a"), usual(), CALLER);
    refused(
        &w,
        A,
        || register_guarded(&w, A, &item("b", "/p/b"), CALLER, &refuse),
        |e| matches!(e, Error::AdmissionRefused),
    );
    assert_eq!(items(&w, A).len(), 1);
    // The store takes the next registration normally.
    added(&w, A, &item("c", "/p/c"), usual(), CALLER);
}

#[test]
fn the_guard_error_is_returned_as_it_was_raised() {
    let w = world();
    put(&w, &running(A));
    refused(
        &w,
        A,
        || register_guarded(&w, A, &item("a", "/p/a"), CALLER, &|_| Err(Error::Busy)),
        |e| matches!(e, Error::Busy),
    );
}

#[test]
fn the_guard_runs_once_after_admission_and_before_the_duplicate_lookup() {
    let w = world();
    put(&w, &running(A));
    let first = item("first", "/p/a");
    added(&w, A, &first, usual(), CALLER);
    let calls = Cell::new(0);
    let counting = |_: &hf_storage::TaskSnapshot<'_>| {
        calls.set(calls.get() + 1);
        Ok(())
    };
    // A duplicate still runs the guard, and a passing guard returns the stored item.
    let again = item("again", "/p/a");
    let Registered::Existing(found) = register_guarded(&w, A, &again, CALLER, &counting).unwrap()
    else {
        panic!("expected a duplicate");
    };
    assert_eq!((*found, calls.get()), (first.clone(), 1));
    // A refusing guard wins over a duplicate: nothing is returned as registered.
    calls.set(0);
    let refusing = |_: &hf_storage::TaskSnapshot<'_>| {
        calls.set(calls.get() + 1);
        Err(Error::AdmissionRefused)
    };
    let before = state(&w, A);
    let error = register_guarded(&w, A, &again, CALLER, &refusing).unwrap_err();
    assert!(matches!(error, Error::AdmissionRefused), "{error:?}");
    assert_eq!((calls.get(), state(&w, A)), (1, before));
}

#[test]
fn the_guard_does_not_run_when_admission_refuses() {
    let w = world();
    put(&w, &create(A, "completed", Some(0), "p"));
    put(&w, &running(B));
    w.store
        .replace_artifacts_fixture(&tid(B), false, &[], later(5))
        .unwrap();
    let calls = Cell::new(0);
    let counting = |_: &hf_storage::TaskSnapshot<'_>| {
        calls.set(calls.get() + 1);
        Ok(())
    };
    type Check = fn(&Error) -> bool;
    let cases: [(&str, Check); 3] = [
        (A, |e| matches!(e, Error::TaskFinished)),
        (B, |e| matches!(e, Error::Incompatible)),
        (C, |_| true),
    ];
    for (id, matches) in cases {
        let error = register_guarded(&w, id, &item("x", "/p/x"), CALLER, &counting).unwrap_err();
        assert!(matches(&error), "{id}: {error:?}");
    }
    assert_eq!(calls.get(), 0);
    assert_eq!(manifest(&w, A), "NONE");
}

#[test]
fn the_guard_reads_the_transactions_own_view_of_the_task_rows() {
    let w = world();
    let mut task = running(A);
    task.process = Some(process(500));
    put(&w, &task);
    let seen = Cell::new(0);
    let read = |snapshot: &hf_storage::TaskSnapshot<'_>| {
        let record = snapshot.record(&tid(A)).unwrap().unwrap();
        seen.set(record.process.unwrap().pid);
        let related = snapshot
            .related_callers(0, &[seen.get()], Some(100))
            .unwrap();
        assert_eq!(related.len(), 1);
        Ok(())
    };
    added(&w, A, &item("a", "/p/a"), usual(), CALLER);
    // The process row changes after an earlier look; the guard reports the stored value.
    w.raw()
        .execute("UPDATE task_processes SET pid=777 WHERE task=?1", [A])
        .unwrap();
    register_guarded(&w, A, &item("b", "/p/b"), CALLER, &read).unwrap();
    assert_eq!(seen.get(), 777);
}
