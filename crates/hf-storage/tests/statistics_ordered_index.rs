#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Ordered Statistics derivative publication and bounded keyset reads.

mod common;
mod feed_support;
mod read_session_support;

use common::{deadline, default_limits};
use feed_support::{Root, host, read, root as make_root, task};
use hf_domain::task_read::TaskId;
use hf_storage::{
    Error, Limits, ReadSession, StatisticsIndexKey, StatisticsIndexPublish, StatisticsIndexRow,
    Store,
};
use read_session_support::edit_main;

fn id(text: &str) -> TaskId {
    TaskId::new(text.to_owned()).unwrap()
}

fn row(task: &str, started_at: f64, payload: &[u8]) -> StatisticsIndexRow {
    StatisticsIndexRow {
        task: id(task),
        started_at,
        payload: payload.to_vec(),
    }
}

fn open_writer(root: &Root, limits: Limits) -> Store {
    Store::open(&root.path, limits, deadline(), common::lease::lease_port()).unwrap()
}

fn page(
    root: &Root,
    limits: Limits,
    since: f64,
    before: f64,
    after: Option<&StatisticsIndexKey>,
    limit: usize,
) -> hf_storage::Result<Option<hf_storage::StatisticsIndexPage>> {
    let session = ReadSession::open(&root.path, limits, deadline(), common::lease::lease_port())?;
    let mut result = None;
    session.snapshot(deadline(), |snapshot| {
        result = Some(snapshot.statistics_index_page(since, before, after, limit)?);
        Ok(())
    })?;
    Ok(result.unwrap())
}

#[path = "statistics_ordered_index/lookup.rs"]
mod lookup_tests;

#[test]
fn ordered_rows_use_half_open_bounds_and_exclusive_stable_task_id_keysets() {
    let root = make_root(vec![task("seed")]);
    let writer = open_writer(&root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    let rows = [
        row("at-start", 10.0, b"start"),
        row("tie-b", 11.0, b"b"),
        row("tie-a", 11.0, b"a"),
        row("at-end", 12.0, b"end"),
    ];
    assert_eq!(
        writer
            .publish_statistics_rows(&stamp, b"meta", &rows, deadline())
            .unwrap(),
        StatisticsIndexPublish::Published
    );
    drop(writer);

    let first = page(&root, host(), 10.0, 12.0, None, 2).unwrap().unwrap();
    assert_eq!(
        first
            .rows
            .iter()
            .map(|r| (r.started_at, r.task.as_str()))
            .collect::<Vec<_>>(),
        [(10.0, "at-start"), (11.0, "tie-a")]
    );
    assert!(first.has_more);
    let key = StatisticsIndexKey {
        started_at: first.rows[1].started_at,
        task: first.rows[1].task.clone(),
    };
    let second = page(&root, host(), 10.0, 12.0, Some(&key), 2)
        .unwrap()
        .unwrap();
    assert_eq!(
        second
            .rows
            .iter()
            .map(|r| (r.started_at, r.task.as_str()))
            .collect::<Vec<_>>(),
        [(11.0, "tie-b")]
    );
    assert!(!second.has_more);
    assert_eq!(second.rows[0].payload, b"b");
    let metadata = read(&root, host(), |snapshot| {
        snapshot.statistics_index_metadata()
    })
    .unwrap();
    assert_eq!(metadata.as_deref(), Some(&b"meta"[..]));
}

#[test]
fn non_finite_rows_are_refused_and_empty_publication_is_a_valid_index() {
    let root = make_root(vec![task("seed")]);
    let writer = open_writer(&root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(matches!(
            writer.publish_statistics_rows(
                &stamp,
                b"",
                &[row("invalid", invalid, b"x")],
                deadline()
            ),
            Err(Error::StatisticsIndexUnavailable)
        ));
    }
    assert_eq!(
        writer
            .publish_statistics_rows(&stamp, b"empty", &[], deadline())
            .unwrap(),
        StatisticsIndexPublish::Published
    );
    drop(writer);
    let empty = page(&root, host(), 0.0, 20.0, None, 20).unwrap().unwrap();
    assert!(empty.rows.is_empty());
    assert!(!empty.has_more);
    assert_eq!(
        read(&root, host(), |snapshot| snapshot
            .statistics_index_metadata())
        .unwrap()
        .as_deref(),
        Some(&b"empty"[..])
    );
}

#[test]
fn payload_bounds_are_enforced_for_publication_and_session_reads() {
    let root = make_root(vec![task("seed")]);
    let small = Limits {
        max_rows: 1,
        max_bytes: 8,
    };
    let writer = open_writer(&root, small);
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    assert!(matches!(
        writer.publish_statistics_rows(
            &stamp,
            b"1234",
            &[row("too-big", 1.0, b"12345")],
            deadline()
        ),
        Err(Error::LimitExceeded)
    ));
    assert_eq!(
        writer
            .publish_statistics_rows(&stamp, b"m", &[row("one", 1.0, b"1234")], deadline())
            .unwrap(),
        StatisticsIndexPublish::Published
    );
    drop(writer);

    let narrow = Limits {
        max_rows: 1,
        max_bytes: 3,
    };
    let session =
        ReadSession::open(&root.path, narrow, deadline(), common::lease::lease_port()).unwrap();
    let mut indexed = None;
    let result = session.snapshot(deadline(), |snapshot| {
        indexed = Some(snapshot.statistics_index_page(0.0, 2.0, None, 1)?);
        Ok(())
    });
    assert!(matches!(result, Err(Error::LimitExceeded)));
}

#[test]
fn later_row_over_session_aggregate_budget_returns_prefix_and_more() {
    let root = make_root(vec![task("seed")]);
    let writer = open_writer(&root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    writer
        .publish_statistics_rows(
            &stamp,
            b"",
            &[row("first", 1.0, b"ab"), row("second", 2.0, b"cd")],
            deadline(),
        )
        .unwrap();
    drop(writer);

    let narrow = Limits {
        max_rows: 2,
        max_bytes: 3,
    };
    let result = page(&root, narrow, 0.0, 3.0, None, 2).unwrap().unwrap();
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0].task.as_str(), "first");
    assert!(result.has_more);
}

#[test]
fn legacy_v1_payload_and_ordered_v2_rows_can_coexist() {
    let root = make_root(vec![task("seed")]);
    let writer = open_writer(&root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    assert_eq!(
        writer
            .publish_statistics_index(&stamp, b"legacy", deadline())
            .unwrap(),
        StatisticsIndexPublish::Published
    );
    writer
        .publish_statistics_rows(&stamp, b"meta", &[row("seed", 1.0, b"ordered")], deadline())
        .unwrap();
    drop(writer);

    let legacy = read(&root, host(), |snapshot| snapshot.statistics_index()).unwrap();
    assert_eq!(legacy.as_deref(), Some(&b"legacy"[..]));
    let ordered = page(&root, host(), 0.0, 2.0, None, 5).unwrap().unwrap();
    assert_eq!(ordered.rows[0].payload, b"ordered");
}

#[test]
fn stale_source_revision_and_another_physical_root_never_publish_old_rows() {
    let original = make_root(vec![task("seed")]);
    let first = open_writer(&original, default_limits());
    let stale = first.enable_statistics_index(deadline()).unwrap();
    first
        .add_task_fixture(&task("new-source"), deadline())
        .unwrap();
    assert_eq!(
        first
            .publish_statistics_rows(&stale, b"old", &[row("seed", 1.0, b"x")], deadline())
            .unwrap(),
        StatisticsIndexPublish::Stale
    );
    drop(first);

    let other = make_root(vec![task("seed")]);
    let second = open_writer(&other, default_limits());
    assert!(matches!(
        second.publish_statistics_rows(&stale, b"foreign", &[row("seed", 1.0, b"x")], deadline()),
        Err(Error::StaleOwnership)
    ));
}

#[test]
fn damaged_ordered_payload_is_rejected_by_integrity_validation() {
    let root = make_root(vec![task("seed")]);
    let writer = open_writer(&root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    writer
        .publish_statistics_rows(&stamp, b"meta", &[row("seed", 1.0, b"intact")], deadline())
        .unwrap();
    drop(writer);

    edit_main(
        &root.path,
        "UPDATE statistics_ordered_rows SET payload=x'626164' WHERE task='seed'",
    );
    let result = page(&root, host(), 0.0, 2.0, None, 10);
    assert!(matches!(result, Err(Error::StatisticsIndexUnavailable)));
}

#[test]
fn manifest_digest_rejects_ascii_digest_with_embedded_nul_suffix() {
    let root = make_root(vec![task("seed")]);
    let writer = open_writer(&root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    writer
        .publish_statistics_rows(&stamp, b"meta", &[row("seed", 1.0, b"payload")], deadline())
        .unwrap();
    drop(writer);

    edit_main(
        &root.path,
        "UPDATE statistics_ordered_manifest SET digest=digest||char(0)||'suffix' WHERE singleton=1",
    );
    assert!(matches!(
        page(&root, host(), 0.0, 2.0, None, 10),
        Err(Error::StatisticsIndexUnavailable)
    ));
}

#[test]
fn a_stale_index_after_source_change_is_reported_as_absent() {
    let root = make_root(vec![task("seed")]);
    let writer = open_writer(&root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    writer
        .publish_statistics_rows(&stamp, b"meta", &[row("seed", 1.0, b"payload")], deadline())
        .unwrap();
    writer
        .add_task_fixture(&task("changed"), deadline())
        .unwrap();
    drop(writer);
    assert!(page(&root, host(), 0.0, 2.0, None, 10).unwrap().is_none());
}

#[test]
fn query_rejects_invalid_bounds_and_normalizes_negative_zero_for_keyset() {
    let root = make_root(vec![task("seed")]);
    let writer = open_writer(&root, default_limits());
    let stamp = writer.enable_statistics_index(deadline()).unwrap();
    writer
        .publish_statistics_rows(&stamp, b"", &[row("zero", -0.0, b"z")], deadline())
        .unwrap();
    drop(writer);

    assert!(matches!(
        page(&root, host(), f64::NAN, 1.0, None, 1),
        Err(Error::InvalidTaskQuery)
    ));
    assert!(matches!(
        page(&root, host(), 1.0, 1.0, None, 1),
        Err(Error::InvalidTaskQuery)
    ));
    let after = StatisticsIndexKey {
        started_at: -0.0,
        task: id("zero"),
    };
    let empty = page(&root, host(), 0.0, 1.0, Some(&after), 1)
        .unwrap()
        .unwrap();
    assert!(empty.rows.is_empty());
    assert!(!empty.has_more);
}
