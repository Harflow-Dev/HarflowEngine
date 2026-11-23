#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! A lease taken by another process between the creation of the store files and the opening of
//! the store: the initializer waits for it and is neither refused nor left without its store.
mod common;
use common::{Fixture, deadline, default_limits};
use hf_application::lease::{LeaseError, LeaseMode};
use hf_domain::capture::FileIdentity;
use hf_storage::{Error, Store, WriterOptions};
use std::{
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
/// Delegates to the file lease and answers the first `busy` shared requests of
/// `store.lock` with `Busy`, as another process that took the exclusive lease between
/// the creation of the files and the opening of the store would.
struct GapLease {
    inner: std::sync::Arc<dyn hf_application::lease::LeasePort>,
    busy: usize,
    shared_attempts: std::sync::atomic::AtomicUsize,
}
impl hf_application::lease::LeasePort for GapLease {
    fn acquire(
        &self,
        path: &Path,
        mode: LeaseMode,
        create: bool,
        deadline: Instant,
    ) -> Result<Box<dyn hf_application::lease::LeaseGuard>, LeaseError> {
        if mode == LeaseMode::Shared && path.ends_with("store.lock") {
            let seen = self
                .shared_attempts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if seen < self.busy {
                return Err(LeaseError::Busy);
            }
        }
        self.inner.acquire(path, mode, create, deadline)
    }
}
fn gap(busy: usize) -> std::sync::Arc<GapLease> {
    std::sync::Arc::new(GapLease {
        inner: common::lease::lease_port(),
        busy,
        shared_attempts: std::sync::atomic::AtomicUsize::new(0),
    })
}

#[test]
fn a_lease_taken_in_the_gap_after_initialization_is_waited_for_not_refused() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    let leases = gap(4);
    let store = Store::initialize_runtime_in_place(
        &root,
        &identity(&root),
        default_limits(),
        deadline(),
        leases.clone(),
        WriterOptions::suppressed(),
        &|| true,
    )
    .unwrap()
    .expect("the initializer still gets its store");
    assert!(
        leases
            .shared_attempts
            .load(std::sync::atomic::Ordering::SeqCst)
            > 4,
        "the open retried after each busy answer"
    );
    assert!(store.task_dataset_present(deadline()).unwrap());
}

#[test]
fn a_lease_held_through_the_deadline_after_initialization_is_busy() {
    let fixture = Fixture::new();
    let root = fixture.path().join("state");
    private_dir(&root);
    let result = Store::initialize_runtime_in_place(
        &root,
        &identity(&root),
        default_limits(),
        Instant::now() + Duration::from_millis(300),
        gap(usize::MAX),
        WriterOptions::suppressed(),
        &|| true,
    );
    // Busy while the open waited, or an expired deadline when the wait ran out first.
    assert!(
        matches!(result, Err(Error::Busy | Error::DeadlineExceeded)),
        "{:?}",
        result.err()
    );
}
