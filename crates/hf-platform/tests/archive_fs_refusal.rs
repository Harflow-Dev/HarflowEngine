#![cfg(any(target_os = "macos", target_os = "linux"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A filesystem without an atomic no-replace rename refuses closed and leaves the state as it
//! was; the same call succeeds once the rename works.
#[allow(dead_code)]
#[path = "archive_fs/support.rs"]
mod support;
use hf_application::ctl::state_recover::flow::{ArchiveMutationPort, RecoveryError};
use hf_platform::ctl::archive_fs::ExclusiveRenamePort;
use std::{fs, io, os::unix::fs::MetadataExt};
use support::{Fault, Fixture};

/// A filesystem that cannot do an atomic no-replace rename: `renameat2` reports `EINVAL` (or
/// `ENOSYS` on an old kernel) and nothing is renamed.
struct UnsupportedRename(i32);
impl ExclusiveRenamePort for UnsupportedRename {
    fn rename_exclusive(
        &self,
        _: &std::os::fd::OwnedFd,
        _: &str,
        _: &std::os::fd::OwnedFd,
        _: &str,
    ) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(self.0))
    }
}

#[test]
fn unsupported_exclusive_rename_fails_closed_keeps_state_and_retry_completes() {
    for errno in [nix::libc::EINVAL, nix::libc::ENOSYS] {
        let f = Fixture::new();
        let expected = &f.journal.inventory.entries["store.identity"];
        let before = fs::metadata(f.root.join("store.identity")).unwrap();
        let unsupported = UnsupportedRename(errno);
        for _ in 0..2 {
            assert_eq!(
                f.archive_with(&unsupported, &Fault { boundary: None })
                    .move_entry(&f.journal, "store.identity", expected),
                Err(RecoveryError::InfrastructureUnavailable),
                "errno {errno}"
            );
            let kept = fs::metadata(f.root.join("store.identity")).unwrap();
            assert_eq!((before.dev(), before.ino()), (kept.dev(), kept.ino()));
            assert_eq!(fs::read(f.root.join("store.identity")).unwrap(), f.original);
            assert!(!f.data.join("store.identity").exists());
        }
        f.archive(&Fault { boundary: None })
            .move_entry(&f.journal, "store.identity", expected)
            .unwrap();
        assert!(!f.root.join("store.identity").exists());
        assert_eq!(fs::read(f.data.join("store.identity")).unwrap(), f.original);
    }
}

#[test]
fn unsupported_exclusive_rename_of_the_sidecar_keeps_it_in_place() {
    let f = Fixture::new();
    let source = f.root.join("store.sqlite3-shm");
    fs::write(&source, b"sidecar exact bytes").unwrap();
    assert_eq!(
        f.archive_with(
            &UnsupportedRename(nix::libc::EINVAL),
            &Fault { boundary: None }
        )
        .move_shm(&f.journal),
        Err(RecoveryError::InfrastructureUnavailable)
    );
    assert_eq!(fs::read(&source).unwrap(), b"sidecar exact bytes");
    assert!(!f.data.join("store.sqlite3-shm").exists());
    f.archive(&Fault { boundary: None })
        .move_shm(&f.journal)
        .unwrap();
    assert!(!source.exists());
}
