#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The `NoStore` evidence basis of a maintenance session, and the removal of the lock
//! files a session created: a root with no store of either engine has no owner rows to
//! read, a root holding any reserved name keeps the unreadable basis, and a session
//! removes only the lock files it created, only while it still holds them.
mod common;
use common::{Fixture, deadline, default_limits};
use hf_application::{
    ctl::state_recover::{
        RecoveryFsPort,
        evidence::{Basis, EvidenceSet, assess},
    },
    process::IdentityPort,
};
use hf_domain::{
    capture::FileIdentity,
    process::{IdentityObservation, ProcessIdentity},
};
use hf_storage::{EvidenceBounds, MaintenanceSession, SessionRequest, Store};
use std::{
    fs,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const OP: &str = "0123456789abcdef0123456789abcdef";

struct TestFs;
impl RecoveryFsPort for TestFs {
    fn create_lock(&self, root: &Path, name: &str) -> std::io::Result<bool> {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join(name))
        {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    }
    fn free_space(&self, _: &Path) -> std::io::Result<u64> {
        Ok(u64::MAX)
    }
}
/// Nothing is alive.
struct Nobody;
impl IdentityPort for Nobody {
    fn identity(&self, _: u32) -> Option<ProcessIdentity> {
        None
    }
    fn observe(&self, _: &ProcessIdentity) -> IdentityObservation {
        IdentityObservation::Dead
    }
}

fn root_in(fixture: &Fixture) -> PathBuf {
    let root = fixture.path().join("state");
    fs::create_dir(&root).unwrap();
    root
}
fn id(path: &Path) -> FileIdentity {
    let metadata = fs::symlink_metadata(path).unwrap();
    FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}
fn session(root: &Path) -> MaintenanceSession {
    let request = SessionRequest {
        root_identity: id(root),
        lock_identity: None,
    };
    MaintenanceSession::acquire_within(
        root,
        &request,
        Arc::new(TestFs),
        common::lease::lease_port(),
        Duration::from_millis(200),
    )
    .unwrap()
}
fn read(root: &Path) -> EvidenceSet {
    session(root)
        .evidence(OP, EvidenceBounds::default())
        .unwrap()
}
fn names(root: &Path) -> Vec<String> {
    let mut found: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    found
}
fn touch(root: &Path, name: &str) {
    fs::write(root.join(name), b"x").unwrap();
}

#[test]
fn a_stray_root_has_no_store_and_passes_the_assessment() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    touch(&root, "stray.txt");
    let set = read(&root);
    assert_eq!(set.basis, Basis::NoStore);
    assert!(set.items.is_empty());
    let evidence = assess(&set, &Nobody).expect("no owner rows exist");
    assert_eq!(evidence.basis, Basis::NoStore);
    assert!(evidence.checked.is_empty());
}

#[test]
fn a_stray_directory_tree_and_own_locks_beside_it_still_have_no_store() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    fs::create_dir_all(root.join("notes/deep")).unwrap();
    touch(&root, "notes/deep/file");
    touch(&root, "store.lock");
    touch(&root, "io.lock");
    assert_eq!(read(&root).basis, Basis::NoStore);
}

#[test]
fn a_root_with_only_own_locks_is_empty_and_is_not_a_no_store_verdict() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    touch(&root, "store.lock");
    touch(&root, "io.lock");
    assert_ne!(read(&root).basis, Basis::NoStore);
    // A root with nothing: the session creates the locks, and the root is still empty.
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    assert_ne!(read(&root).basis, Basis::NoStore);
}

#[test]
fn every_reserved_name_keeps_the_unreadable_basis() {
    let reserved_files = [
        ".harflow-store.lock",
        ".harflow-store.json",
        ".harflow-store.json.pending",
        ".harflow-recovery.json",
        ".harflow-recovery.json.pending",
        "store.sqlite3",
        "store.sqlite3-shm",
        "store.sqlite3-wal",
        "store.identity",
        "store.watermark",
        "store.fence",
        "store.wal-acceptance",
        "store.recovery",
        "store.recovery.tmp",
    ];
    for name in reserved_files {
        let fixture = Fixture::new();
        let root = root_in(&fixture);
        touch(&root, "stray.txt");
        touch(&root, name);
        assert_eq!(read(&root).basis, Basis::Unreadable, "{name}");
    }
    for name in [
        "workflows",
        "workflow-runs",
        "workflow-leases",
        "workflow-owners",
        "tasks",
    ] {
        let fixture = Fixture::new();
        let root = root_in(&fixture);
        touch(&root, "stray.txt");
        fs::create_dir(root.join(name)).unwrap();
        assert_eq!(read(&root).basis, Basis::Unreadable, "{name}");
    }
}

#[test]
fn the_legacy_layout_alone_is_not_a_no_store_root() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    for name in [
        "workflows",
        "workflow-runs",
        "workflow-leases",
        "workflow-owners",
    ] {
        fs::create_dir(root.join(name)).unwrap();
    }
    assert_eq!(read(&root).basis, Basis::Unreadable);
}

#[test]
fn a_listing_longer_than_the_bound_is_not_a_no_store_root() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    for number in 0..300 {
        touch(&root, &format!("entry-{number}"));
    }
    assert_eq!(read(&root).basis, Basis::Unreadable);
}

#[test]
fn a_real_store_is_read_as_before() {
    let fixture = Fixture::new();
    let root = fixture.path().join("store");
    Store::initialize_fixture(
        &root,
        default_limits(),
        deadline(),
        common::lease::lease_port(),
    )
    .unwrap();
    let set = read(&root);
    assert_eq!(set.basis, Basis::Clear);
    assert!(assess(&set, &Nobody).is_ok());
}

#[test]
fn a_session_removes_the_lock_files_it_created() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    touch(&root, "stray.txt");
    let session = session(&root);
    assert!(session.store_lock_created() && session.io_lock_created());
    assert_eq!(names(&root), ["io.lock", "store.lock", "stray.txt"]);
    session.discard_created_locks().unwrap();
    assert_eq!(names(&root), ["stray.txt"], "only the files it created");
}

#[test]
fn a_session_keeps_a_lock_file_that_was_already_there() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    touch(&root, "stray.txt");
    touch(&root, "store.lock");
    let lock = id(&root.join("store.lock"));
    let session = session(&root);
    assert!(!session.store_lock_created() && session.io_lock_created());
    session.discard_created_locks().unwrap();
    assert_eq!(names(&root), ["store.lock", "stray.txt"]);
    assert_eq!(id(&root.join("store.lock")), lock, "the same file");
}

#[test]
fn a_lock_file_that_was_replaced_is_not_removed() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    touch(&root, "stray.txt");
    let session = session(&root);
    // Another party swaps the path for a different file while the session is held.
    fs::remove_file(root.join("io.lock")).unwrap();
    fs::write(root.join("io.lock"), b"theirs").unwrap();
    session.discard_created_locks().unwrap();
    assert_eq!(
        fs::read(root.join("io.lock")).unwrap(),
        b"theirs",
        "a file the session did not create is never removed"
    );
    assert!(
        !root.join("store.lock").exists(),
        "its own lock was removed"
    );
}

#[test]
fn a_later_session_creates_fresh_locks_after_the_removal() {
    let fixture = Fixture::new();
    let root = root_in(&fixture);
    touch(&root, "stray.txt");
    {
        let session = session(&root);
        session.discard_created_locks().unwrap();
        assert_eq!(names(&root), ["stray.txt"]);
    }
    let again = self::session(&root);
    assert!(again.store_lock_created() && again.io_lock_created());
}
