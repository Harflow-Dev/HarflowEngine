//! Ports of the task-list watch read: one lease-holding session for the gate and the wait.
use super::{ReadError, TaskSnapshotPort};
use crate::task_watch::{TaskWatchPort, WatchError};
use hf_domain::ctl::state_root::StateRoot;
use std::time::Instant;

/// One open store session, bound to the store it was opened on. It holds its shared lease from
/// `open` until it is dropped, so the gate and the watch always see the same store identity.
/// A replacement of the root after the open ends the watch as unavailable; it never moves to
/// another store.
///
/// Every deadline a session receives is bounded by the operation deadline, which the caller
/// computes once at the start of the command as `start + (wait if cursor) + 2 s`: `with_snapshot`
/// gets `min(read deadline, operation deadline)` and `execute` gets the operation deadline
/// itself, which it must not extend or recompute.
pub trait WatchSessionPort: TaskWatchPort {
    /// Runs `action` inside one read transaction of this session. The transaction closes
    /// before this returns; the session and its lease stay open.
    fn with_snapshot(
        &self,
        deadline: Instant,
        action: &mut dyn FnMut(&dyn TaskSnapshotPort) -> Result<(), ReadError>,
    ) -> Result<(), ReadError>;
}

/// Opens the watch session of one state root.
pub trait WatchOpenPort {
    /// Opens the store at `root`, the root the gate classified. `deadline` is bounded by the
    /// operation deadline; the setup budget is at most two seconds of it. `None` when the root no
    /// longer exists. Contention retries until the setup deadline, then is `StateBusy`. Store
    /// refusals carry the failure the read path reports.
    fn open(
        &self,
        root: &StateRoot,
        deadline: Instant,
    ) -> Result<Option<Box<dyn WatchSessionPort + '_>>, WatchError>;
}
