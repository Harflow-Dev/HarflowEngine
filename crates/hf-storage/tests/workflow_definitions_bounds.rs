#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The catalog bound: every refusal happens before anything is written, and rows seeded
//! directly (no API write of that size) make reads refuse or report malformed rows.
mod common;
mod fixture_support;
mod workflow_definitions_support;
use fixture_support::{World, later, world};
use hf_storage::{CatalogTotals, Change, Error, MAX_CATALOG_BYTES, MAX_CATALOG_DEFINITIONS, Put};
use workflow_definitions_support::{listed, names, seed};

fn seed_rows(w: &World, count: u64) {
    w.raw()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?1)
             INSERT INTO workflow_definitions SELECT 'seed-' || i, x'01' FROM n",
            [i64::try_from(count).unwrap()],
        )
        .unwrap();
}

fn seed_big(w: &World, name: &str, bytes: u64) {
    w.raw()
        .execute(
            "INSERT INTO workflow_definitions VALUES(?1, zeroblob(?2))",
            rusqlite::params![name, i64::try_from(bytes).unwrap()],
        )
        .unwrap();
}

fn totals(w: &World) -> CatalogTotals {
    w.session()
        .workflow_definitions(later(30), |rows| rows.totals())
        .unwrap()
}

fn is_limit(result: &hf_storage::Result<Put>) -> bool {
    matches!(
        result,
        Err(Error::CatalogLimitExceeded { max_definitions, max_bytes })
            if *max_definitions == MAX_CATALOG_DEFINITIONS && *max_bytes == MAX_CATALOG_BYTES
    )
}

#[test]
fn a_new_name_past_the_count_bound_is_refused_and_replace_and_delete_still_work() {
    let w = world();
    seed_rows(&w, MAX_CATALOG_DEFINITIONS - 1);
    let before = totals(&w);
    assert_eq!(before.count, MAX_CATALOG_DEFINITIONS - 1);
    let (last, over, replaced, deleted, then_new) = w
        .store
        .workflow_definitions_write(later(30), |rows| {
            let last = rows.put("last", b"12").unwrap();
            let over = rows.put("one-too-many", b"1");
            let replaced = rows.put("last", b"123").unwrap();
            // The refusal wrote nothing: the count is exactly at the bound.
            assert_eq!(rows.totals().unwrap().count, MAX_CATALOG_DEFINITIONS);
            assert_eq!(rows.get("one-too-many").unwrap(), None);
            let deleted = rows.delete("seed-1").unwrap();
            let then_new = rows.put("one-too-many", b"1").unwrap();
            Ok::<_, Error>(Change::Changed((last, over, replaced, deleted, then_new)))
        })
        .unwrap()
        .unwrap();
    assert_eq!(last, Put::Inserted);
    assert!(is_limit(&over), "{over:?}");
    assert_eq!(replaced, Put::Replaced);
    assert!(deleted);
    assert_eq!(then_new, Put::Inserted);
    assert_eq!(totals(&w).count, MAX_CATALOG_DEFINITIONS);
}

#[test]
fn a_catalog_over_the_count_bound_refuses_list_and_still_reports_totals() {
    let w = world();
    seed_rows(&w, MAX_CATALOG_DEFINITIONS + 1);
    let session = w.session();
    let listing = session.workflow_definitions(later(30), |rows| rows.list());
    assert!(
        matches!(listing, Err(Error::CatalogLimitExceeded { .. })),
        "{listing:?}"
    );
    let in_write = w
        .store
        .workflow_definitions_write(later(30), |rows| {
            Ok::<_, ()>(Change::Unchanged(matches!(
                rows.list(),
                Err(Error::CatalogLimitExceeded { .. })
            )))
        })
        .unwrap();
    assert_eq!(in_write, Ok(true));
    // `totals` is the bound's own probe and reports the over-bound figures as they are.
    assert_eq!(
        totals(&w),
        CatalogTotals {
            count: MAX_CATALOG_DEFINITIONS + 1,
            bytes: MAX_CATALOG_DEFINITIONS + 1
        }
    );
    // Any put is refused (the projected count is over), a delete is not.
    let put = w
        .store
        .workflow_definitions_write(later(30), |rows| {
            let put = rows.put("seed-1", b"1");
            let deleted = rows.delete("seed-2").unwrap();
            Ok::<_, ()>(Change::Unchanged((is_limit(&put), deleted)))
        })
        .unwrap();
    assert_eq!(put, Ok((true, true)));
}

#[test]
fn the_byte_bound_refuses_growth_but_not_same_size_replacement() {
    let w = world();
    let room = 10;
    seed_big(&w, "big", MAX_CATALOG_BYTES - room - 1);
    seed(&w.store, "small", b"1");
    let outcome = w
        .store
        .workflow_definitions_write(later(60), |rows| {
            let at = rows.totals().unwrap();
            assert_eq!(at.bytes, MAX_CATALOG_BYTES - room);
            let too_big = rows.put("new", &[0u8; 11]);
            let fits = rows.put("new", &[0u8; 10]).unwrap();
            // Full: same-size replacement fits, one byte more does not, shrinking does.
            let same = rows.put("new", &[1u8; 10]).unwrap();
            let grow = rows.put("new", &[1u8; 11]);
            let grow_small = rows.put("small", &[1u8; 2]);
            let shrink = rows.put("new", &[1u8; 9]).unwrap();
            let regrow = rows.put("small", &[1u8; 2]).unwrap();
            assert_eq!(rows.totals().unwrap().bytes, MAX_CATALOG_BYTES);
            // A refused put left the old document, and delete still works after it.
            assert_eq!(rows.get("small").unwrap().as_deref(), Some(&[1u8, 1][..]));
            let refused_new = rows.put("other", b"xx");
            assert!(rows.delete("new").unwrap());
            let after_delete = rows.put("other", b"xx").unwrap();
            Ok::<_, ()>(Change::Changed((
                is_limit(&too_big),
                fits,
                same,
                is_limit(&grow),
                is_limit(&grow_small),
                shrink,
                regrow,
                is_limit(&refused_new),
                after_delete,
            )))
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        outcome,
        (
            true,
            Put::Inserted,
            Put::Replaced,
            true,
            true,
            Put::Replaced,
            Put::Replaced,
            true,
            Put::Inserted
        )
    );
}

#[test]
fn a_catalog_over_the_byte_bound_refuses_list() {
    let w = world();
    seed_big(&w, "big", MAX_CATALOG_BYTES + 1);
    let session = w.session();
    let listing = session.workflow_definitions(later(60), |rows| rows.list());
    assert!(
        matches!(listing, Err(Error::CatalogLimitExceeded { .. })),
        "{listing:?}"
    );
    assert_eq!(totals(&w).bytes, MAX_CATALOG_BYTES + 1);
    let get = session
        .workflow_definitions(later(60), |rows| rows.get("nothing"))
        .unwrap();
    assert_eq!(get, None);
}

#[test]
fn a_catalog_at_the_bound_still_lists() {
    let w = world();
    seed_rows(&w, MAX_CATALOG_DEFINITIONS);
    let session = w.session();
    assert_eq!(
        listed(&session).len(),
        usize::try_from(MAX_CATALOG_DEFINITIONS).unwrap()
    );
    assert_eq!(names(&session).first().map(String::as_str), Some("seed-1"));
}

#[test]
fn a_non_blob_document_makes_totals_and_list_report_a_malformed_row() {
    for statement in [
        "INSERT INTO workflow_definitions VALUES('t', 'text document')",
        "INSERT INTO workflow_definitions VALUES('i', 42)",
        "INSERT INTO workflow_definitions VALUES('r', 1.5)",
    ] {
        let w = world();
        seed(&w.store, "ok", b"fine");
        w.raw().execute(statement, []).unwrap();
        let session = w.session();
        let totals = session.workflow_definitions(later(5), |rows| rows.totals());
        assert!(
            matches!(totals, Err(Error::MalformedRow)),
            "{statement}: {totals:?}"
        );
        let listing = session.workflow_definitions(later(5), |rows| rows.list());
        assert!(
            matches!(listing, Err(Error::MalformedRow)),
            "{statement}: {listing:?}"
        );
        let put = w
            .store
            .workflow_definitions_write(later(5), |rows| {
                Ok::<_, ()>(Change::Unchanged(matches!(
                    rows.put("new", b"x"),
                    Err(Error::MalformedRow)
                )))
            })
            .unwrap();
        assert_eq!(put, Ok(true), "{statement}");
    }
}

#[test]
fn at_the_maximum_count_replace_is_allowed_and_a_refused_put_changes_nothing() {
    let w = world();
    seed_rows(&w, MAX_CATALOG_DEFINITIONS);
    let before = listed(&w.session());
    let (replaced, refused) = w
        .store
        .workflow_definitions_write(later(30), |rows| {
            let replaced = rows.put("seed-7", b"replacement").unwrap();
            let refused = rows.put("brand-new", b"x");
            Ok::<_, ()>(Change::Unchanged((replaced, is_limit(&refused))))
        })
        .unwrap()
        .unwrap();
    assert_eq!((replaced, refused), (Put::Replaced, true));
    assert_eq!(
        listed(&w.session()),
        before,
        "Unchanged rolled everything back"
    );
    // A committed refusal path: the refused put in a Changed write leaves only the replace.
    let committed = w
        .store
        .workflow_definitions_write(later(30), |rows| {
            let refused = rows.put("brand-new", b"x");
            assert!(is_limit(&refused));
            Ok::<_, ()>(Change::Changed(()))
        })
        .unwrap();
    assert!(committed.is_ok());
    assert_eq!(listed(&w.session()), before);
}

#[test]
fn replacing_subtracts_the_old_size_from_the_projected_total() {
    let w = world();
    seed_big(&w, "big", MAX_CATALOG_BYTES - 5);
    seed(&w.store, "a", b"12345");
    let (shrunk, regrown, grow_more) = w
        .store
        .workflow_definitions_write(later(60), |rows| {
            // Exactly full: same-size replacement fits, then shrinking frees room.
            let shrunk = rows.put("a", b"abcde").unwrap();
            let regrown = rows.put("a", b"1").unwrap();
            let grow_more = rows.put("a", b"123456");
            assert_eq!(rows.totals().unwrap().bytes, MAX_CATALOG_BYTES - 4);
            Ok::<_, ()>(Change::Unchanged((shrunk, regrown, is_limit(&grow_more))))
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        (shrunk, regrown, grow_more),
        (Put::Replaced, Put::Replaced, true)
    );
}
