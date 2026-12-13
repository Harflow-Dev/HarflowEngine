//! Release and unlock behaviour: failed unlocks, partial reader drops and descriptor flags.
use super::tests::{acquire, case_guard, external_lock_probe, root};
use super::*;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicUsize, Ordering};

fn key_of(path: &Path) -> Key {
    let metadata = fs::metadata(path).unwrap();
    (metadata.dev(), metadata.ino())
}

fn with_state<T>(work: impl FnOnce(&mut State) -> T) -> T {
    let mut state = state().lock().unwrap_or_else(|e| e.into_inner());
    work(&mut state)
}

#[test]
fn failed_unlock_never_authorizes_another_holder() {
    let _serial = case_guard();
    for mode in [LeaseMode::Shared, LeaseMode::Exclusive] {
        let root = root();
        let path = root.join("lease");
        // The guard is forgotten so the explicit release below is the only one.
        std::mem::forget(acquire(&path, mode).unwrap());
        let mut attempts = 0;
        with_state(|state| {
            release(state, key_of(&path), mode, |_| {
                attempts += 1;
                false
            });
        });
        assert_eq!(attempts, 1);
        for later in [LeaseMode::Shared, LeaseMode::Exclusive] {
            assert_eq!(acquire(&path, later).err(), Some(LeaseError::Busy));
        }
        let _ = fs::remove_dir_all(root);
    }
}

#[test]
fn unlock_is_attempted_only_when_the_last_holder_leaves() {
    let _serial = case_guard();
    let root = root();
    let path = root.join("lease");
    std::mem::forget((
        acquire(&path, LeaseMode::Shared).unwrap(),
        acquire(&path, LeaseMode::Shared).unwrap(),
    ));
    let key = key_of(&path);
    let mut calls = 0;
    with_state(|state| {
        release(state, key, LeaseMode::Shared, |entry| {
            calls += 1;
            unlock_entry(entry)
        });
    });
    assert_eq!(calls, 0);
    with_state(|state| {
        release(state, key, LeaseMode::Shared, |entry| {
            calls += 1;
            unlock_entry(entry)
        });
    });
    assert_eq!(calls, 1);
    drop(acquire(&path, LeaseMode::Exclusive).unwrap());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn one_of_several_local_readers_dropping_keeps_the_kernel_lock() {
    let _serial = case_guard();
    let root = root();
    let path = root.join("lease");
    let first = acquire(&path, LeaseMode::Shared).unwrap();
    let second = acquire(&path, LeaseMode::Shared).unwrap();
    assert_eq!(external_lock_probe(&path), "BLOCKED");
    drop(first);
    assert_eq!(external_lock_probe(&path), "BLOCKED");
    drop(second);
    assert_eq!(external_lock_probe(&path), "ACQUIRED");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn acquisition_succeeds_after_the_final_reader_drops() {
    let _serial = case_guard();
    let root = root();
    let path = root.join("lease");
    let readers = [
        acquire(&path, LeaseMode::Shared).unwrap(),
        acquire(&path, LeaseMode::Shared).unwrap(),
    ];
    drop(readers);
    let writer = acquire(&path, LeaseMode::Exclusive).unwrap();
    assert_eq!(external_lock_probe(&path), "BLOCKED");
    drop(writer);
    drop(acquire(&path, LeaseMode::Shared).unwrap());
    assert_eq!(external_lock_probe(&path), "ACQUIRED");
    let _ = fs::remove_dir_all(root);
}

#[cfg(target_os = "linux")]
#[test]
fn lease_descriptors_are_close_on_exec() {
    use nix::fcntl::{FcntlArg, FdFlag, fcntl};
    use std::os::fd::AsRawFd;
    let _serial = case_guard();
    let root = root();
    let path = root.join("lease");
    let guard = acquire(&path, LeaseMode::Shared).unwrap();
    let cloexec = |file: &File| {
        let bits = fcntl(file, FcntlArg::F_GETFD).unwrap();
        FdFlag::from_bits_retain(bits).contains(FdFlag::FD_CLOEXEC)
    };
    with_state(|state| {
        let entry = state.entries.get(&key_of(&path)).unwrap();
        let duplicate: &File = entry.held.as_ref().expect("a held flock");
        assert!(cloexec(&entry.file), "registry descriptor");
        assert!(cloexec(duplicate), "flock duplicate");
        assert_ne!(entry.file.as_raw_fd(), duplicate.as_raw_fd());
    });
    drop(guard);
    let _ = fs::remove_dir_all(root);
}

#[cfg(target_os = "linux")]
#[test]
fn failed_flock_unlock_runs_no_destructor_and_refuses_later_holders() {
    use nix::{errno::Errno, fcntl::Flock};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    fn failing(held: Flock<File>) -> Result<File, (Flock<File>, Errno)> {
        CALLS.fetch_add(1, Ordering::SeqCst);
        Err((held, Errno::EIO))
    }
    let _serial = case_guard();
    let root = root();
    let path = root.join("lease");
    std::mem::forget(acquire(&path, LeaseMode::Exclusive).unwrap());
    let key = key_of(&path);
    with_state(|state| {
        release(state, key, LeaseMode::Exclusive, |entry| {
            lock_linux::unlock(&mut entry.held, failing)
        });
        let entry = state.entries.get(&key).unwrap();
        assert!(entry.held.is_some(), "the lock object is kept");
        assert!(entry.writer, "the entry stays a writer");
    });
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    // A `Flock` destructor would have unlocked the file.
    assert_eq!(external_lock_probe(&path), "BLOCKED");
    for later in [LeaseMode::Shared, LeaseMode::Exclusive] {
        assert_eq!(acquire(&path, later).err(), Some(LeaseError::Busy));
    }
    let _ = fs::remove_dir_all(root);
}
