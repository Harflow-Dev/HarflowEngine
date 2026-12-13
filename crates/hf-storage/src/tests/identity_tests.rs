#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Birth-time policy of file identities.
use crate::{binding::FileIdentity, qualify::WalStamp};
use std::time::{Duration, SystemTime};

const DEVICE: u64 = 7;
const INODE: u64 = 42;

fn birth(seconds: u64) -> Option<SystemTime> {
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
}

fn file(device: u64, inode: u64, created: Option<SystemTime>) -> FileIdentity {
    FileIdentity::new(device, inode, created)
}

fn stamp(device: u64, inode: u64, created: Option<SystemTime>) -> WalStamp {
    WalStamp::new(device, inode, created)
}

#[test]
fn file_identity_differing_only_in_birth_time_is_unequal() {
    assert_ne!(
        file(DEVICE, INODE, birth(100)),
        file(DEVICE, INODE, birth(200))
    );
}

#[test]
fn file_identity_without_birth_time_on_both_sides_compares_device_and_inode() {
    assert_eq!(file(DEVICE, INODE, None), file(DEVICE, INODE, None));
    assert_ne!(file(DEVICE, INODE, None), file(DEVICE, INODE + 1, None));
    assert_ne!(file(DEVICE, INODE, None), file(DEVICE + 1, INODE, None));
}

#[test]
fn file_identity_with_birth_time_on_one_side_only_is_unequal_in_both_orders() {
    assert_ne!(file(DEVICE, INODE, birth(100)), file(DEVICE, INODE, None));
    assert_ne!(file(DEVICE, INODE, None), file(DEVICE, INODE, birth(100)));
}

#[test]
fn file_identity_with_equal_birth_times_is_equal() {
    assert_eq!(
        file(DEVICE, INODE, birth(100)),
        file(DEVICE, INODE, birth(100))
    );
}

#[test]
fn file_identity_with_different_inode_is_unequal_despite_equal_birth_time() {
    assert_ne!(
        file(DEVICE, INODE, birth(100)),
        file(DEVICE, INODE + 1, birth(100))
    );
}

#[test]
fn wal_stamp_differing_only_in_birth_time_is_unequal() {
    assert_ne!(
        stamp(DEVICE, INODE, birth(100)),
        stamp(DEVICE, INODE, birth(200))
    );
}

#[test]
fn wal_stamp_without_birth_time_on_both_sides_compares_device_and_inode() {
    assert_eq!(stamp(DEVICE, INODE, None), stamp(DEVICE, INODE, None));
    assert_ne!(stamp(DEVICE, INODE, None), stamp(DEVICE, INODE + 1, None));
    assert_ne!(stamp(DEVICE, INODE, None), stamp(DEVICE + 1, INODE, None));
}

#[test]
fn wal_stamp_with_birth_time_on_one_side_only_is_unequal_in_both_orders() {
    assert_ne!(stamp(DEVICE, INODE, birth(100)), stamp(DEVICE, INODE, None));
    assert_ne!(stamp(DEVICE, INODE, None), stamp(DEVICE, INODE, birth(100)));
}

#[test]
fn wal_stamp_with_equal_birth_times_is_equal() {
    assert_eq!(
        stamp(DEVICE, INODE, birth(100)),
        stamp(DEVICE, INODE, birth(100))
    );
}

#[test]
fn wal_stamp_with_different_inode_is_unequal_despite_equal_birth_time() {
    assert_ne!(
        stamp(DEVICE, INODE, birth(100)),
        stamp(DEVICE, INODE + 1, birth(100))
    );
}
