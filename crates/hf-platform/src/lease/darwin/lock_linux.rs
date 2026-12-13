//! Linux lease lock: `flock(2)` on the registry's descriptor.
//!
//! Python's state ownership takes `flock` on the same lock files, and on Linux `flock` and
//! fcntl record locks do not conflict, so a record lock would not exclude a live Python
//! holder. The lock is attached to the open file description of a duplicate of the
//! registry descriptor. A `Flock` is never dropped: its `Drop` unlocks, may panic and closes.
use super::{LeaseError, LeaseMode};
use nix::{
    errno::Errno,
    fcntl::{Flock, FlockArg},
};
use std::{fs::File, mem::ManuallyDrop};

/// A held kernel lock whose descriptor is never closed.
pub(super) type Held = ManuallyDrop<Flock<File>>;

/// The unlock operation; production uses `Flock::unlock`.
pub(super) type Unlock = fn(Flock<File>) -> Result<File, (Flock<File>, Errno)>;

pub(super) fn lock(file: &File, mode: LeaseMode) -> Result<Held, LeaseError> {
    let clone = file.try_clone().map_err(|_| LeaseError::Unavailable)?;
    let arg = match mode {
        LeaseMode::Shared => FlockArg::LockSharedNonblock,
        LeaseMode::Exclusive => FlockArg::LockExclusiveNonblock,
    };
    match Flock::lock(clone, arg) {
        Ok(held) => Ok(ManuallyDrop::new(held)),
        // Closing a duplicate descriptor of a failed attempt releases nothing.
        Err((clone, errno)) => {
            drop(clone);
            Err(match errno {
                Errno::EAGAIN => LeaseError::Busy,
                _ => LeaseError::Unavailable,
            })
        }
    }
}

/// Unlocks and closes the duplicate. On failure the lock object is stored back, still never
/// dropped, and `false` is returned so the caller keeps the entry unavailable.
pub(super) fn unlock(held: &mut Option<Held>, unlock: Unlock) -> bool {
    let Some(taken) = held.take() else {
        return true;
    };
    match unlock(ManuallyDrop::into_inner(taken)) {
        Ok(clone) => {
            // Closing the duplicate releases nothing: the lock is already gone.
            drop(clone);
            true
        }
        Err((flock, _)) => {
            *held = Some(ManuallyDrop::new(flock));
            false
        }
    }
}
