#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Initializing an existing root as a runtime namespace: an empty root and a root holding
//! only this engine's lock files are initialized in place, a root that is not empty under
//! the leases, or that is not the directory the caller opened, is left alone.
mod common;
use common::{Fixture, deadline, default_limits};
use hf_application::lease::{LeaseError, LeaseMode};
use hf_domain::capture::FileIdentity;
use hf_storage::{Error, Store, WriterOptions};
use std::{
    cell::Cell,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    time::{Duration, Instant},
};

fn private_dir(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn identity(path: &Path) -> FileIdentity {
    let metadata = fs::symlink_metadata(path).unwrap();
    FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}
fn names(root: &Path) -> Vec<String> {
    let mut found: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    found
}
fn in_place(
    root: &Path,
    expected: &FileIdentity,
    empty: &dyn Fn() -> bool,
) -> Result<Option<Store>, Error> {
    Store::initialize_runtime_in_place(
        root,
        expected,
        default_limits(),
        deadline(),
        common::lease::lease_port(),
        WriterOptions::suppressed(),
        empty,
    )
}
fn reopen(root: &Path) -> Store {
    Store::open_with(
        root,
        default_limits(),
        deadline(),
        common::lease::lease_port(),
        WriterOptions::suppressed(),
    )
    .unwrap()
}
const STORE_FILES: [&str; 3] = ["store.sqlite3", "store.identity", "store.watermark"];
fn has_store_files(root: &Path) -> bool {
    names(root)
        .iter()
        .any(|name| STORE_FILES.contains(&name.as_str()) || name.starts_with("store.sqlite3"))
}

#[test]
fn an_empty_root_is_initialized_in_place() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    let before = identity(&root);
    let store = in_place(&root, &before, &|| true)
        .unwrap()
        .expect("a store");
    assert_eq!(identity(&root), before, "the root keeps its inode");
    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    let found = names(&root);
    for name in ["store.lock", "io.lock", "store.sqlite3", "store.identity"] {
        assert!(found.iter().any(|f| f == name), "{name} in {found:?}");
    }
    assert!(store.task_dataset_present(deadline()).unwrap());
    drop(store);
    // The row went through the normal write path, so the watermark agrees with it.
    assert!(reopen(&root).task_dataset_present(deadline()).unwrap());
}

#[test]
fn a_root_holding_only_this_engines_locks_is_initialized_in_place() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    fs::write(root.join("store.lock"), b"").unwrap();
    fs::write(root.join("io.lock"), b"").unwrap();
    let (lock, io) = (
        identity(&root.join("store.lock")),
        identity(&root.join("io.lock")),
    );
    let store = in_place(&root, &identity(&root), &|| true)
        .unwrap()
        .expect("a store");
    assert_eq!(
        identity(&root.join("store.lock")),
        lock,
        "the locks are reused"
    );
    assert_eq!(identity(&root.join("io.lock")), io);
    assert!(store.task_dataset_present(deadline()).unwrap());
    drop(store);
    assert!(reopen(&root).task_dataset_present(deadline()).unwrap());
}

#[test]
fn a_root_with_one_own_lock_is_initialized_in_place() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    fs::write(root.join("io.lock"), b"").unwrap();
    let store = in_place(&root, &identity(&root), &|| true)
        .unwrap()
        .expect("a store");
    assert!(store.task_dataset_present(deadline()).unwrap());
}

#[test]
fn the_emptiness_check_runs_once_under_both_exclusive_leases() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    let calls = Cell::new(0);
    let probe = common::lease::lease_port();
    let held = || {
        calls.set(calls.get() + 1);
        for name in ["store.lock", "io.lock"] {
            for mode in [LeaseMode::Shared, LeaseMode::Exclusive] {
                let busy = probe
                    .acquire(&root.join(name), mode, false, deadline())
                    .err();
                assert_eq!(busy, Some(LeaseError::Busy), "{name} {mode:?}");
            }
        }
        true
    };
    in_place(&root, &identity(&root), &held).unwrap().unwrap();
    assert_eq!(calls.get(), 1);
}

#[test]
fn a_root_that_is_not_empty_under_the_leases_is_left_alone() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    fs::write(root.join("stray.txt"), b"mine").unwrap();
    let calls = Cell::new(0);
    let declined = || {
        calls.set(calls.get() + 1);
        false
    };
    let result = in_place(&root, &identity(&root), &declined).unwrap();
    assert!(result.is_none(), "declined, no store");
    assert_eq!(calls.get(), 1);
    assert!(!has_store_files(&root), "nothing of a store was created");
    assert_eq!(fs::read(root.join("stray.txt")).unwrap(), b"mine");
    for name in names(&root) {
        assert!(
            ["stray.txt", "store.lock", "io.lock"].contains(&name.as_str()),
            "unexpected entry {name}"
        );
    }
}

#[test]
fn another_directory_identity_is_replaced_and_nothing_is_created() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    let other = fixture.path().join("other");
    private_dir(&root);
    private_dir(&other);
    let called = Cell::new(false);
    let check = || {
        called.set(true);
        true
    };
    let error = in_place(&root, &identity(&other), &check).err();
    assert!(matches!(error, Some(Error::Replaced)), "{error:?}");
    assert!(!called.get(), "the emptiness check never ran");
    assert!(!has_store_files(&root));
}

#[test]
fn a_root_replaced_after_it_was_opened_is_refused() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    let opened = identity(&root);
    fs::rename(&root, fixture.path().join("moved")).unwrap();
    private_dir(&root);
    assert_ne!(identity(&root), opened);
    let error = in_place(&root, &opened, &|| true).err();
    assert!(matches!(error, Some(Error::Replaced)), "{error:?}");
    assert!(!has_store_files(&root));
    assert!(!has_store_files(&fixture.path().join("moved")));
}

#[test]
fn a_symlinked_root_or_ancestor_is_refused_and_nothing_is_written_through_it() {
    let fixture = Fixture::new();
    let real = fixture.path().join("real");
    private_dir(&real);
    let link = fixture.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let error = in_place(&link, &identity(&real), &|| true).err();
    assert!(matches!(error, Some(Error::InvalidRoot)), "{error:?}");
    assert!(!has_store_files(&real));
    // An ancestor that is a symlink is refused before any lease is taken.
    let inner = real.join("state");
    private_dir(&inner);
    let through = link.join("state");
    let error = in_place(&through, &identity(&inner), &|| true).err();
    assert!(matches!(error, Some(Error::InvalidRoot)), "{error:?}");
    assert!(
        names(&inner).is_empty(),
        "nothing written: {:?}",
        names(&inner)
    );
}

#[test]
fn a_regular_file_or_a_missing_path_is_not_a_root() {
    let fixture = Fixture::new();
    let file = fixture.path().join("file");
    fs::write(&file, b"x").unwrap();
    let any = FileIdentity {
        device: 1,
        inode: 1,
    };
    assert!(in_place(&file, &any, &|| true).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"x");
    let missing = fixture.path().join("missing");
    assert!(in_place(&missing, &any, &|| true).is_err());
    assert!(!missing.exists(), "no root is created");
}

#[test]
fn a_busy_lease_is_reported_and_nothing_is_created() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    fs::write(root.join("store.lock"), b"").unwrap();
    let leases = common::lease::lease_port();
    let _held = leases
        .acquire(
            &root.join("store.lock"),
            LeaseMode::Shared,
            false,
            deadline(),
        )
        .unwrap();
    let called = Cell::new(false);
    let check = || {
        called.set(true);
        true
    };
    let error = in_place(&root, &identity(&root), &check).err();
    assert!(matches!(error, Some(Error::Busy)), "{error:?}");
    assert!(!called.get());
    assert!(!has_store_files(&root));
}

#[test]
fn an_expired_deadline_is_refused_before_anything_is_created() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    let result = Store::initialize_runtime_in_place(
        &root,
        &identity(&root),
        default_limits(),
        Instant::now() - Duration::from_millis(1),
        common::lease::lease_port(),
        WriterOptions::suppressed(),
        &|| true,
    );
    assert!(matches!(result, Err(Error::DeadlineExceeded)));
    assert!(names(&root).is_empty());
}

#[test]
fn two_initializers_one_wins_and_the_other_sees_a_busy_or_a_store() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    let expected = identity(&root);
    let first = in_place(&root, &expected, &|| true).unwrap().unwrap();
    // The root is no longer empty: a second caller whose check re-reads it declines, and
    // one that never got the leases would be told `Busy`.
    let second = in_place(&root, &expected, &|| !has_store_files(&root));
    match second {
        Ok(None) | Err(Error::Busy) => {}
        other => panic!(
            "a second initializer must not initialize again: {:?}",
            other.map(|s| s.is_some())
        ),
    }
    assert!(first.task_dataset_present(deadline()).unwrap());
    drop(first);
    assert!(reopen(&root).task_dataset_present(deadline()).unwrap());
}

#[test]
fn a_missing_root_is_created_with_the_dataset_row() {
    let fixture = Fixture::new();
    let root = fixture.path().join("created");
    let store = Store::initialize_runtime(
        &root,
        default_limits(),
        deadline(),
        common::lease::lease_port(),
        WriterOptions::suppressed(),
    )
    .unwrap();
    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    assert!(store.task_dataset_present(deadline()).unwrap());
    drop(store);
    assert!(reopen(&root).task_dataset_present(deadline()).unwrap());
}

#[test]
fn an_existing_directory_is_never_taken_by_the_missing_root_path() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    let result = Store::initialize_runtime(
        &root,
        default_limits(),
        deadline(),
        common::lease::lease_port(),
        WriterOptions::suppressed(),
    );
    assert!(matches!(result, Err(Error::InvalidRoot)));
    assert!(names(&root).is_empty());
}

#[test]
fn fixture_roots_keep_their_row_less_behaviour() {
    let fixture = Fixture::new();
    let root = fixture.path().join("fixture");
    let store = Store::initialize_fixture(
        &root,
        default_limits(),
        deadline(),
        common::lease::lease_port(),
    )
    .unwrap();
    assert!(
        !store.task_dataset_present(deadline()).unwrap(),
        "only the runtime initializers publish the dataset row"
    );
}
