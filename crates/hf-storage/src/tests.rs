#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{Limits, Store, TaskFixture};
use hf_application::task_read::TaskRow;
use hf_domain::task_read::{
    AuthorizedScope, Coverage, PageFilter, StoredObservation, TaskId, TaskQuery,
};
use std::time::{Duration, Instant};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
    sync::{Mutex, OnceLock},
};

static STAGE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static FIXTURE_GATE: Mutex<()> = Mutex::new(());

#[path = "../tests/common/lease.rs"]
pub(crate) mod lease;

/// A raw connection for tampering: like a store owner it leaves `-wal` in place on close.
pub(crate) fn raw_connection(path: impl AsRef<std::path::Path>) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(path).unwrap();
    crate::connection::suppress_checkpoints(&connection).unwrap();
    connection
}

pub(crate) fn fixture_guard() -> std::sync::MutexGuard<'static, ()> {
    FIXTURE_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn select_stage(name: String) {
    *STAGE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(name);
}

mod capture_atomicity_tests;
mod capture_refusal_tests;
mod capture_tests;
mod commit_sequence_tests;
mod conversation_tests;
mod event_seek_tests;
mod event_snapshot_tests;
mod identity_tests;
mod initialize_tests;
mod io_wait_tests;
mod natural_terminal_tests;
mod ownership_atomicity_tests;
mod ownership_tests;
mod read_session_deadline_tests;
mod recovery_gate_tests;
mod recovery_tests;
#[path = "tests/resource_ledger/mod.rs"]
mod resource_ledger;
mod scan_bound_tests;
mod scratch_tests;
mod survey_combined_tests;
mod survey_tests;
mod task_read_snapshot_tests;
mod task_watch_atomicity_tests;
mod task_watch_tests;
mod wal_idle_interrupt_tests;
mod wal_idle_tests;
mod wal_owner_tests;
mod watermark_tests;

struct StageChild(Child);
impl Drop for StageChild {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub(crate) fn stage(name: &str) {
    let selected = STAGE.get_or_init(|| Mutex::new(None));
    let matches = selected.lock().unwrap().as_deref() == Some(name);
    if matches {
        println!("STAGE:{name}");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
}

#[test]
fn configured_store_connection_enforces_wal_full_and_foreign_keys() {
    let _guard = fixture_guard();
    let parent = std::env::temp_dir().join(format!("hf-storage-pragmas-{}", std::process::id()));
    let _ = fs::remove_dir_all(&parent);
    fs::create_dir(&parent).unwrap();
    let parent = fs::canonicalize(parent).unwrap();
    let root = parent.join("store");
    let store = Store::initialize_fixture(
        &root,
        Limits::default(),
        Instant::now() + Duration::from_secs(2),
        crate::tests::lease::lease_port(),
    )
    .unwrap();
    let connection = store.connection.lock().unwrap();

    let journal: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    let synchronous: u32 = connection
        .query_row("PRAGMA synchronous", [], |row| row.get(0))
        .unwrap();
    let foreign_keys: u32 = connection
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .unwrap();

    assert_eq!(journal.to_lowercase(), "wal");
    assert_eq!(synchronous, 2);
    assert_eq!(foreign_keys, 1);
    drop(connection);
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn mutex_saturation_refuses_immediately_without_a_late_write() {
    let _guard = fixture_guard();
    let parent = std::env::temp_dir().join(format!("hf-storage-admission-{}", std::process::id()));
    let _ = fs::remove_dir_all(&parent);
    fs::create_dir(&parent).unwrap();
    let parent = fs::canonicalize(parent).unwrap();
    let root = parent.join("store");
    let store = Store::initialize_fixture(
        &root,
        Limits::default(),
        Instant::now() + Duration::from_secs(2),
        crate::tests::lease::lease_port(),
    )
    .unwrap();
    let guard = store.connection.lock().unwrap();

    assert!(matches!(
        store.apply_batch(
            &[super::Mutation::Insert {
                key: "queued".into(),
                value: b"must-not-land".to_vec(),
            }],
            Instant::now() + Duration::from_secs(2),
        ),
        Err(super::Error::Busy)
    ));
    drop(guard);
    assert!(
        store
            .read_batch(&["queued".into()], Instant::now() + Duration::from_secs(2))
            .unwrap()
            .is_empty()
    );
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn already_expired_deadline_rejects_without_a_write() {
    let _guard = fixture_guard();
    let parent = std::env::temp_dir().join(format!("hf-storage-expired-{}", std::process::id()));
    let _ = fs::remove_dir_all(&parent);
    fs::create_dir(&parent).unwrap();
    let parent = fs::canonicalize(parent).unwrap();
    let root = parent.join("store");
    let store = Store::initialize_fixture(
        &root,
        Limits::default(),
        Instant::now() + Duration::from_secs(2),
        crate::tests::lease::lease_port(),
    )
    .unwrap();

    assert!(matches!(
        store.apply_batch(
            &[super::Mutation::Insert {
                key: "expired".into(),
                value: b"must-not-land".to_vec(),
            }],
            Instant::now() - Duration::from_millis(1),
        ),
        Err(super::Error::DeadlineExceeded)
    ));
    assert!(
        store
            .read_batch(&["expired".into()], Instant::now() + Duration::from_secs(2))
            .unwrap()
            .is_empty()
    );
    drop(store);
    fs::remove_dir_all(parent).unwrap();
}

#[test]
fn interrupted_open_or_recovery_boundary_child() {
    let Ok(root) = std::env::var("HF_STORAGE_STAGE_ROOT") else {
        return;
    };
    *STAGE.get_or_init(|| Mutex::new(None)).lock().unwrap() =
        Some(std::env::var("HF_STORAGE_STAGE_NAME").unwrap());
    let name = std::env::var("HF_STORAGE_STAGE_NAME").unwrap();
    if name.contains("source_open") {
        let _ = Store::open(
            &root,
            Limits::default(),
            Instant::now() + Duration::from_secs(10),
            crate::tests::lease::lease_port(),
        );
    } else {
        let _ = Store::recover(
            &root,
            Instant::now() + Duration::from_secs(10),
            crate::tests::lease::lease_port(),
        );
    }
}

#[test]
fn killing_at_observed_store_boundaries_releases_locks_and_preserves_reopenability() {
    let _guard = fixture_guard();
    for stage_name in [
        "before_source_open",
        "after_source_open",
        "before_checkpoint",
        "after_checkpoint",
    ] {
        kill_at_boundary(stage_name);
    }
}

fn snapshot_row(value: &str) -> TaskRow {
    TaskRow {
        id: TaskId::new(value.to_owned()).unwrap(),
        stamp: 1,
        session: None,
        observation: StoredObservation {
            recorded_status: None,
            active: None,
            exited: None,
            drained: None,
            owned: None,
        },
        header: Vec::new(),
        status: None,
    }
}

fn snapshot_coverage() -> Coverage {
    Coverage {
        discovery_complete: true,
        ownership_complete: true,
        source_complete: true,
    }
}

fn kill_at_boundary(stage_name: &str) {
    let parent = std::env::temp_dir().join(format!(
        "hf-storage-stage-{}-{stage_name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&parent);
    fs::create_dir(&parent).unwrap();
    let parent = fs::canonicalize(parent).unwrap();
    let root = parent.join("store");
    let store = Store::initialize_fixture(
        &root,
        Limits::default(),
        Instant::now() + Duration::from_secs(2),
        crate::tests::lease::lease_port(),
    )
    .unwrap();
    store
        .apply_batch(
            &[super::Mutation::Put {
                key: "stable".into(),
                value: b"ok".to_vec(),
            }],
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap();
    drop(store);
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::interrupted_open_or_recovery_boundary_child",
            "--nocapture",
        ])
        .env("HF_STORAGE_STAGE_ROOT", &root)
        .env("HF_STORAGE_STAGE_NAME", stage_name)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut child = StageChild(child);
    let output = child.0.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if sender.send(line.ok()).is_err() {
                return;
            }
        }
        let _ = sender.send(None);
    });
    let mut found = false;
    for _ in 0..32 {
        let line = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("stage child output timeout")
            .expect("stage child exited before boundary");
        if line.trim() == format!("STAGE:{stage_name}") {
            found = true;
            break;
        }
    }
    assert!(found, "stage {stage_name} was not reached");
    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
    let reopened = Store::open(
        &root,
        Limits::default(),
        Instant::now() + Duration::from_secs(2),
        crate::tests::lease::lease_port(),
    )
    .unwrap();
    assert_eq!(
        reopened
            .read_batch(&["stable".into()], Instant::now() + Duration::from_secs(2))
            .unwrap()[0]
            .value,
        b"ok"
    );
    drop(reopened);
    fs::remove_dir_all(parent).unwrap();
}
