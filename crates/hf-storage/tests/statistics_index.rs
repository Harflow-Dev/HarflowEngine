#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Optional Statistics storage: source stamps fence derivative publication, while unrelated
//! store writes leave the source revision stable.
mod common;
mod fixture_support;
use common::default_limits;
use fixture_support::{A, B, World, later, one, task, tid, world};
use hf_storage::{
    Error, FixtureLine, STATISTICS_INDEX_MAX_BYTES, StatisticsIndexPublish, StatisticsSourceStamp,
    Store,
};
use std::{fs, path::Path};

fn stamp(world: &World) -> Option<StatisticsSourceStamp> {
    stamp_result(world).unwrap()
}

fn stamp_result(world: &World) -> hf_storage::Result<Option<StatisticsSourceStamp>> {
    world
        .session()
        .snapshot(later(5), |snapshot| snapshot.statistics_source_stamp())
}

fn index(world: &World) -> Option<Vec<u8>> {
    world
        .session()
        .snapshot(later(5), |snapshot| snapshot.statistics_index())
        .unwrap()
}

fn reopen(root: &Path) -> Store {
    Store::open(
        root,
        default_limits(),
        later(5),
        common::lease::lease_port(),
    )
    .unwrap()
}

#[test]
fn absent_optional_component_reads_none_without_installing_it() {
    let world = world();
    let before = common::durable_tree(&world.root);
    assert_eq!(stamp(&world), None);
    assert_eq!(index(&world), None);
    assert_eq!(common::durable_tree(&world.root), before);
}

#[test]
fn enable_is_idempotent_and_publication_round_trips_durably() {
    let world = world();
    let root = world.root.clone();
    let sequence = one::<i64>(
        &world.db(),
        "SELECT value FROM commit_sequence WHERE singleton=1",
        [],
    );
    let first = world.store.enable_statistics_index(later(5)).unwrap();
    let second = world.store.enable_statistics_index(later(5)).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.revision(), 1);
    assert_eq!(
        one::<i64>(
            &world.db(),
            "SELECT value FROM commit_sequence WHERE singleton=1",
            [],
        ),
        sequence + 1,
        "the first installation commits once and the repeated enable is a no-op"
    );
    assert_eq!(stamp(&world), Some(first.clone()));
    assert!(matches!(
        world
            .store
            .publish_statistics_index(&first, b"index-v1", later(5)),
        Ok(StatisticsIndexPublish::Published)
    ));
    assert_eq!(index(&world), Some(b"index-v1".to_vec()));
    drop(world.store);
    assert_eq!(stamp_at(&root), Some(first));
    assert_eq!(index_at(&root), Some(b"index-v1".to_vec()));
}

#[test]
fn task_fact_writes_invalidate_and_stale_publication_cannot_replace_newer_data() {
    let world = world();
    let initial = world.store.enable_statistics_index(later(5)).unwrap();
    assert!(matches!(
        world
            .store
            .publish_statistics_index(&initial, b"old", later(5)),
        Ok(StatisticsIndexPublish::Published)
    ));
    world.add(&task(A, "completed", Some(0), true));
    let current = stamp(&world).unwrap();
    assert!(current.revision() > initial.revision());
    assert_eq!(index(&world), None);
    assert!(matches!(
        world
            .store
            .publish_statistics_index(&current, b"new", later(5)),
        Ok(StatisticsIndexPublish::Published)
    ));
    assert!(matches!(
        world
            .store
            .publish_statistics_index(&initial, b"stale", later(5)),
        Ok(StatisticsIndexPublish::Stale)
    ));
    assert_eq!(index(&world), Some(b"new".to_vec()));
}

#[test]
fn an_open_read_snapshot_keeps_its_stamp_and_payload_during_a_concurrent_fact_write() {
    let world = world();
    world.add(&task(A, "completed", Some(0), true));
    let source = world.store.enable_statistics_index(later(5)).unwrap();
    assert!(matches!(
        world
            .store
            .publish_statistics_index(&source, b"before-write", later(5)),
        Ok(StatisticsIndexPublish::Published)
    ));
    let session = world.session();
    session
        .snapshot(later(5), |snapshot| {
            assert_eq!(snapshot.statistics_source_stamp()?, Some(source.clone()));
            assert_eq!(snapshot.statistics_index()?, Some(b"before-write".to_vec()));
            world.add(&task(B, "completed", Some(0), true));
            assert_eq!(snapshot.statistics_source_stamp()?, Some(source.clone()));
            assert_eq!(snapshot.statistics_index()?, Some(b"before-write".to_vec()));
            Ok(())
        })
        .unwrap();
    let after = stamp(&world).unwrap();
    assert!(after.revision() > source.revision());
    assert_eq!(index(&world), None);
}

#[test]
fn event_and_non_fact_task_header_writes_preserve_the_source_revision() {
    let world = world();
    world.add(&task(A, "completed", Some(0), true));
    let before = world.store.enable_statistics_index(later(5)).unwrap();
    assert!(matches!(
        world
            .store
            .publish_statistics_index(&before, b"still-current", later(5)),
        Ok(StatisticsIndexPublish::Published)
    ));
    world
        .store
        .append_event_record_fixture(
            &tid(A),
            &FixtureLine::Event {
                seq: 1,
                kind: "output".into(),
                body: b"output".to_vec(),
            },
            later(5),
        )
        .unwrap();
    world
        .raw()
        .execute(
            "UPDATE task_headers SET session='other-session',drained=0 WHERE id=?1",
            [A],
        )
        .unwrap();
    assert_eq!(stamp(&world), Some(before));
    assert_eq!(index(&world), Some(b"still-current".to_vec()));
}

#[test]
fn coverage_changes_invalidate_once_while_noop_and_generation_updates_preserve_revision() {
    let world = world();
    let initial = world.store.enable_statistics_index(later(5)).unwrap();
    assert!(matches!(
        world
            .store
            .publish_statistics_index(&initial, b"coverage-index", later(5)),
        Ok(StatisticsIndexPublish::Published)
    ));
    world
        .raw()
        .execute("UPDATE task_dataset SET discovery=0 WHERE singleton=1", [])
        .unwrap();
    let changed = stamp(&world).unwrap();
    assert_eq!(changed.revision(), initial.revision() + 1);
    assert_eq!(index(&world), None);
    world
        .raw()
        .execute(
            "UPDATE task_dataset SET discovery=discovery,generation=lower(hex(randomblob(16))) WHERE singleton=1",
            [],
        )
        .unwrap();
    assert_eq!(stamp(&world), Some(changed));
}

#[test]
fn invalid_or_oversized_payloads_are_not_served() {
    let world = world();
    let current = world.store.enable_statistics_index(later(5)).unwrap();
    assert!(matches!(
        world
            .store
            .publish_statistics_index(&current, b"valid", later(5)),
        Ok(StatisticsIndexPublish::Published)
    ));
    assert!(matches!(
        world.store.publish_statistics_index(
            &current,
            &vec![b'x'; STATISTICS_INDEX_MAX_BYTES + 1],
            later(5)
        ),
        Err(Error::LimitExceeded)
    ));
    world
        .raw()
        .execute(
            "UPDATE statistics_index_payload SET payload=?1",
            [b"corrupt".as_slice()],
        )
        .unwrap();
    assert!(matches!(
        world
            .session()
            .snapshot(later(5), |snapshot| snapshot.statistics_index()),
        Err(Error::StatisticsIndexUnavailable)
    ));
}

#[test]
fn missing_trigger_makes_the_component_unavailable_and_is_not_repaired() {
    let world = world();
    world.store.enable_statistics_index(later(5)).unwrap();
    world
        .raw()
        .execute("DROP TRIGGER statistics_index_facts_update", [])
        .unwrap();
    assert!(matches!(
        stamp_result(&world),
        Err(Error::StatisticsIndexUnavailable)
    ));
    assert!(matches!(
        world.store.enable_statistics_index(later(5)),
        Err(Error::StatisticsIndexUnavailable)
    ));
}

#[test]
fn a_copied_root_cannot_accept_the_original_roots_stamp() {
    let world = world();
    let original_stamp = world.store.enable_statistics_index(later(5)).unwrap();
    let root = world.root.clone();
    let copy = world.scratch.path().join("copy");
    drop(world.store);
    read_session_support_checkpoint(&root);
    copy_tree(&root, &copy);
    let copied_store = reopen(&copy);
    let copied_stamp = copied_store.enable_statistics_index(later(5)).unwrap();
    assert_eq!(original_stamp.generation(), copied_stamp.generation());
    assert_eq!(original_stamp.epoch(), copied_stamp.epoch());
    assert_eq!(original_stamp.revision(), copied_stamp.revision());
    assert!(matches!(
        copied_store.publish_statistics_index(&original_stamp, b"foreign", later(5)),
        Err(Error::StaleOwnership)
    ));
    assert_eq!(index_at(&copy), None);
}

fn stamp_at(root: &Path) -> Option<StatisticsSourceStamp> {
    let session = hf_storage::ReadSession::open(
        root,
        default_limits(),
        later(5),
        common::lease::lease_port(),
    )
    .unwrap();
    session
        .snapshot(later(5), |snapshot| snapshot.statistics_source_stamp())
        .unwrap()
}

fn index_at(root: &Path) -> Option<Vec<u8>> {
    let session = hf_storage::ReadSession::open(
        root,
        default_limits(),
        later(5),
        common::lease::lease_port(),
    )
    .unwrap();
    session
        .snapshot(later(5), |snapshot| snapshot.statistics_index())
        .unwrap()
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

fn read_session_support_checkpoint(root: &Path) {
    let connection = rusqlite::Connection::open(root.join("store.sqlite3")).unwrap();
    connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    drop(connection);
    let _ = fs::remove_file(root.join("store.sqlite3-shm"));
    fs::write(root.join("store.sqlite3-wal"), b"").unwrap();
}
