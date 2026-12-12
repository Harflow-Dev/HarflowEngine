#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Workflow definition rows: round trips, ordering, case handling, replacement and the
//! rollback of `Unchanged` and failing closures, observed through fresh read sessions.
mod common;
mod fixture_support;
mod workflow_definitions_support;
use fixture_support::{later, world};
use hf_storage::{Change, Put};
use workflow_definitions_support::{document, listed, names, put_all, put_one, seed};

#[test]
fn bytes_including_non_ascii_utf8_round_trip_through_a_read_session() {
    let w = world();
    let documents: [(&str, &[u8]); 4] = [
        ("plain", b"{\"a\":1}"),
        (
            "unicode-\u{e9}\u{4e2d}",
            "{\"k\":\"caf\u{e9} \u{1f600}\"}".as_bytes(),
        ),
        ("binary", &[0x00, 0xff, 0x80, 0x00, 0x7f]),
        ("empty", b""),
    ];
    let results = put_all(&w.store, &documents);
    assert_eq!(results, vec![Put::Inserted; 4]);
    let session = w.session();
    for (name, bytes) in documents {
        assert_eq!(document(&session, name).as_deref(), Some(bytes), "{name}");
    }
    let found = session
        .workflow_definitions(later(5), |rows| {
            Ok((
                rows.find("UNICODE-\u{e9}\u{4e2d}")?,
                rows.find("UNICODE-\u{c9}\u{4e2d}")?,
            ))
        })
        .unwrap();
    // Folding is ASCII only: the non-ASCII letters must match exactly.
    assert_eq!(found, (Some("unicode-\u{e9}\u{4e2d}".to_owned()), None));
}

#[test]
fn list_is_ordered_by_the_bytes_of_name_plus_json() {
    let w = world();
    let rows: Vec<(&str, &[u8])> = ["b", "a b", "A1", "a.b", "a-b", "a"]
        .into_iter()
        .map(|n| (n, n.as_bytes()))
        .collect();
    let _ = put_all(&w.store, &rows);
    // "a.json" < "a b.json"? No: ' ' (0x20) < '-' (0x2d) < '.' (0x2e) < 'j'; uppercase sorts first.
    let expected = ["A1", "a b", "a-b", "a.b", "a", "b"];
    assert_eq!(names(&w.session()), expected);
    // The write transaction sees the same order and the content matches the names.
    let in_write: Vec<String> = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            let all = rows.list().unwrap();
            assert!(all.iter().all(|d| d.document == d.name.as_bytes()));
            Ok::<_, ()>(Change::Unchanged(all.into_iter().map(|d| d.name).collect()))
        })
        .unwrap()
        .unwrap();
    assert_eq!(in_write, expected);
}

#[test]
fn case_variants_conflict_and_exact_operations_ignore_other_cases() {
    let w = world();
    seed(&w.store, "foo", b"1");
    let outcome = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            let conflict = rows.put("Foo", b"2").unwrap();
            assert_eq!(
                conflict,
                Put::CaseConflict {
                    stored: "foo".into()
                }
            );
            assert_eq!(rows.get("FOO").unwrap(), None);
            assert_eq!(rows.get("foo").unwrap().as_deref(), Some(&b"1"[..]));
            assert_eq!(rows.find("FOO").unwrap().as_deref(), Some("foo"));
            assert_eq!(rows.find("missing").unwrap(), None);
            assert!(!rows.delete("FOO").unwrap());
            Ok::<_, ()>(Change::Changed(()))
        })
        .unwrap();
    assert!(outcome.is_ok());
    let session = w.session();
    assert_eq!(names(&session), ["foo"]);
    assert_eq!(document(&session, "foo").as_deref(), Some(&b"1"[..]));
}

#[test]
fn a_stored_uppercase_name_keeps_its_spelling() {
    let w = world();
    seed(&w.store, "Foo", b"1");
    assert_eq!(put_one(&w.store, "Foo", b"3"), Put::Replaced);
    let conflict = put_one(&w.store, "foo", b"2");
    assert_eq!(
        conflict,
        Put::CaseConflict {
            stored: "Foo".into()
        }
    );
    let session = w.session();
    assert_eq!(document(&session, "Foo").as_deref(), Some(&b"3"[..]));
    assert_eq!(document(&session, "foo"), None);
}

#[test]
fn replace_updates_bytes_and_delete_of_an_absent_row_is_false() {
    let w = world();
    assert_eq!(put_one(&w.store, "wf", b"old"), Put::Inserted);
    assert_eq!(put_one(&w.store, "wf", b"newer"), Put::Replaced);
    let (gone, absent, again) = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            let absent = rows.delete("nope").unwrap();
            let gone = rows.delete("wf").unwrap();
            let again = rows.delete("wf").unwrap();
            Ok::<_, ()>(Change::Changed((gone, absent, again)))
        })
        .unwrap()
        .unwrap();
    assert_eq!((gone, absent, again), (true, false, false));
    assert!(listed(&w.session()).is_empty());
}

#[test]
fn the_name_length_check_refuses_empty_and_overlong_names() {
    let w = world();
    let long = "x".repeat(101);
    let outcome = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            Ok::<_, ()>(Change::Unchanged((
                rows.put("", b"x").is_err(),
                rows.put(&long, b"x").is_err(),
                rows.put(&long[..100], b"x").is_ok(),
            )))
        })
        .unwrap()
        .unwrap();
    assert_eq!(outcome, (true, true, true));
}

#[test]
fn unchanged_and_closure_errors_leave_the_store_as_it_was() {
    let w = world();
    seed(&w.store, "keep", b"1");
    let before = listed(&w.session());
    let unchanged = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            assert_eq!(rows.put("added", b"x").unwrap(), Put::Inserted);
            assert_eq!(rows.put("keep", b"changed").unwrap(), Put::Replaced);
            Ok::<_, ()>(Change::Unchanged("reported"))
        })
        .unwrap();
    assert_eq!(unchanged, Ok("reported"));
    assert_eq!(listed(&w.session()), before);
    let failed = w
        .store
        .workflow_definitions_write(later(5), |rows| {
            assert!(rows.delete("keep").unwrap());
            assert_eq!(rows.put("added", b"x").unwrap(), Put::Inserted);
            Err::<Change<()>, _>("closure failed")
        })
        .unwrap();
    assert_eq!(failed, Err("closure failed"));
    assert_eq!(listed(&w.session()), before);
}

#[test]
fn a_read_session_opened_earlier_sees_later_commits_on_its_next_read() {
    let w = world();
    let session = w.session();
    assert!(names(&session).is_empty());
    seed(&w.store, "later", b"1");
    assert_eq!(names(&session), ["later"]);
}
