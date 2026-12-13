#![cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The bounded host refresh publishes a validated derivative and refuses uncertain ancestry.
mod ctl_reads_store_support;

use ctl_reads_store_support::{exclusive, id, later, scratch, store, task};
use hf_domain::task_read::Coverage;
use hf_host::statistics_index;
use hf_interfaces::ctl::statistics_index::STATISTICS_INDEX_FORMAT;
use hf_storage::{
    Error, Limits, ReadSession, StatisticsIndexPublish, StatisticsIndexRow, Store, TaskFixture,
};
use std::{path::Path, process::Command, time::Instant};

fn sql(root: &Path, statement: &str) -> String {
    // Preserve the fixture WAL, as the engine does on close.
    let script = "import os,sqlite3,sys; db=sqlite3.connect(sys.argv[1]); cur=db.execute(sys.argv[2]); print(cur.fetchone()[0] if cur.description else '',flush=True); db.commit(); os._exit(0)";
    let output = Command::new("python3")
        .args(["-c", script])
        .arg(root.join("store.sqlite3"))
        .arg(statement)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn index(root: &Path) -> hf_storage::Result<Option<(Vec<u8>, Vec<StatisticsIndexRow>)>> {
    let session = ReadSession::open(
        root,
        Limits::default(),
        later(),
        hf_platform::lease::shared(),
    )?;
    let mut result = None;
    session.snapshot(later(), |snapshot| {
        result = Some(match snapshot.statistics_index_view()? {
            None => None,
            Some(view) => {
                let metadata = view.metadata()?;
                let page = view.page(-1.0e12, 1.0e12, None, 100)?;
                if page.has_more {
                    return Err(hf_storage::Error::InvalidTaskQuery);
                }
                Some((metadata, page.rows))
            }
        });
        Ok(())
    })?;
    Ok(result.unwrap())
}

fn seed_valid_ancestry(root: &Path) {
    let writer = store(root);
    writer
        .add_task_fixture(&task(1, "running", None, 1, "/repo"), later())
        .unwrap();
    let mut terminal = task(2, "completed", Some(0), 1, "/repo");
    terminal.facts.continuation_of = Some(id(1));
    terminal.facts.chain_root = Some(id(1).as_str().to_owned());
    writer.add_task_fixture(&terminal, later()).unwrap();
}

#[test]
fn refresh_publishes_valid_running_and_terminal_ancestry_and_tracks_new_source_facts() {
    let _one = exclusive();
    let scratch = scratch("statistics-index-refresh");
    let root = scratch.0.join("store");
    seed_valid_ancestry(&root);

    let expired = Instant::now()
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap();
    assert!(matches!(
        statistics_index::refresh(&root, expired),
        Err(Error::DeadlineExceeded)
    ));
    assert_eq!(
        statistics_index::refresh(&root, later()).unwrap(),
        Some(StatisticsIndexPublish::Published)
    );
    let (metadata, rows) = index(&root).unwrap().unwrap();
    assert_eq!(metadata, STATISTICS_INDEX_FORMAT);
    assert_eq!(
        rows.iter().map(|row| row.task.clone()).collect::<Vec<_>>(),
        [id(1), id(2)]
    );

    let writer = Store::open(
        &root,
        Limits::default(),
        later(),
        hf_platform::lease::shared(),
    )
    .unwrap();
    let mut added = task(3, "completed", Some(0), 1, "/repo");
    added.facts.continuation_of = Some(id(2));
    added.facts.chain_root = Some(id(1).as_str().to_owned());
    writer.add_task_fixture(&added, later()).unwrap();
    drop(writer);

    assert!(index(&root).unwrap().is_none());
    assert_eq!(
        statistics_index::refresh(&root, later()).unwrap(),
        Some(StatisticsIndexPublish::Published)
    );
    let (metadata, rows) = index(&root).unwrap().unwrap();
    assert_eq!(metadata, STATISTICS_INDEX_FORMAT);
    assert_eq!(rows.len(), 3);
}

#[test]
fn watch_manifest_with_invalid_utf8_digest_is_unavailable() {
    let _one = exclusive();
    let scratch = scratch("statistics-index-invalid-digest");
    let root = scratch.0.join("store");
    seed_valid_ancestry(&root);
    assert_eq!(
        statistics_index::refresh(&root, later()).unwrap(),
        Some(StatisticsIndexPublish::Published)
    );

    let invalid = "80".repeat(64);
    let statement = format!(
        "UPDATE statistics_ordered_manifest SET digest=CAST(x'{invalid}' AS TEXT) WHERE singleton=1"
    );
    sql(&root, &statement);
    let read = index(&root);
    assert!(
        matches!(read, Err(Error::StatisticsIndexUnavailable)),
        "{read:?}"
    );
}

#[test]
fn damaged_derivative_refresh_refuses_without_blocking_normal_task_writes() {
    let _one = exclusive();
    let scratch = scratch("statistics-index-damaged-table");
    let root = scratch.0.join("store");
    seed_valid_ancestry(&root);
    assert_eq!(
        statistics_index::refresh(&root, later()).unwrap(),
        Some(StatisticsIndexPublish::Published)
    );

    sql(
        &root,
        "ALTER TABLE statistics_ordered_rows RENAME TO statistics_ordered_rows_damaged",
    );
    let refreshed = statistics_index::refresh(&root, later());
    assert!(
        matches!(refreshed, Err(Error::StatisticsIndexUnavailable)),
        "{refreshed:?}"
    );

    let writer = Store::open(
        &root,
        Limits::default(),
        later(),
        hf_platform::lease::shared(),
    )
    .unwrap();
    writer
        .add_task_fixture(&task(3, "running", None, 1, "/repo"), later())
        .unwrap();
    drop(writer);
    assert_eq!(
        sql(
            &root,
            "SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND tbl_name IN ('task_facts','task_headers')",
        ),
        "0"
    );
}

#[test]
fn refresh_does_not_publish_incomplete_sources_or_missing_ancestry() {
    let _one = exclusive();
    let incomplete_scratch = scratch("statistics-index-incomplete");
    let incomplete_root = incomplete_scratch.0.join("store");
    let incomplete = store(&incomplete_root);
    incomplete
        .replace_task_fixture(
            &TaskFixture {
                rows: Vec::new(),
                launches: Vec::new(),
                coverage: Coverage {
                    discovery_complete: false,
                    ownership_complete: true,
                    source_complete: true,
                },
            },
            later(),
        )
        .unwrap();
    drop(incomplete);
    assert_eq!(
        statistics_index::refresh(&incomplete_root, later()).unwrap(),
        None
    );
    assert!(index(&incomplete_root).unwrap().is_none());

    let ancestry_scratch = scratch("statistics-index-missing-ancestry");
    let ancestry_root = ancestry_scratch.0.join("store");
    let writer = store(&ancestry_root);
    let mut orphan = task(4, "completed", Some(0), 1, "/repo");
    orphan.facts.continuation_of = Some(id(99));
    orphan.facts.chain_root = Some(id(99).as_str().to_owned());
    writer.add_task_fixture(&orphan, later()).unwrap();
    drop(writer);
    assert_eq!(
        statistics_index::refresh(&ancestry_root, later()).unwrap(),
        None
    );
    assert!(index(&ancestry_root).unwrap().is_none());
}
