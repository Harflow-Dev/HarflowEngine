//! How the task-list watcher reads a `ReadSession` failure.
//!
//! Contention is classified first with the read path's own rule (`ReadRefusal::Busy`: a busy
//! lease, an overrun deadline, or raw SQLite busy or locked), so it never reaches the
//! infrastructure arms.
use crate::{Error, ReadRefusal};
use hf_application::task_watch::WatchError;

/// What one failed poll means for the wait.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PollFailure {
    /// Contention or an overrun poll budget: try again at the next poll.
    Retry,
    /// The observation infrastructure is unreadable, or the store was replaced: an
    /// `unavailable` result.
    Unavailable,
    /// The store is not one this engine can read: `state_incompatible`.
    Incompatible,
}

pub(crate) fn is_contention(error: &Error) -> bool {
    ReadRefusal::from(error) == ReadRefusal::Busy
}

pub(crate) fn poll_failure(error: &Error) -> PollFailure {
    if is_contention(error) {
        return PollFailure::Retry;
    }
    match error {
        Error::Replaced
        | Error::TaskWatchUnavailable
        | Error::Io(_)
        | Error::Sqlite(_)
        | Error::ReadUnavailable(_) => PollFailure::Unavailable,
        _ => PollFailure::Incompatible,
    }
}

/// A path that cannot be probed: a missing or unreadable component is not a store.
pub(crate) fn probe_error(error: Error) -> WatchError {
    match error {
        Error::Busy => WatchError::StateBusy,
        Error::DeadlineExceeded => WatchError::DeadlineExceeded,
        Error::Io(error) if error.kind() == std::io::ErrorKind::NotFound => {
            WatchError::StateIncompatible
        }
        Error::Io(_) | Error::Sqlite(_) => WatchError::ControlUnavailable,
        _ => WatchError::StateIncompatible,
    }
}
