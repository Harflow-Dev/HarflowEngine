//! `task-list-watch`: the caller gate, then one invalidation wait on the session the gate
//! admitted.
//!
//! Order: usage, markers, root classification (an absent or empty root answers
//! `state_missing` without opening anything), then in one snapshot the damage check and the
//! lineage under the shared lease, then the wait. A damaged record refuses as undecidable
//! before lineage is read, as the contract owner's caller detection does (it fails on any
//! unreadable task document, which masks an agent ancestor too). The gate's read transaction
//! closes before the first wait; the session and its lease stay open across it.
use super::{
    ReadError, Reads, StoreFailure,
    gate::{Entry, Family, Observer, enter, guard},
    watch_ports::WatchOpenPort,
};
use crate::{
    task_read::{Authority, TaskAuthorityPort},
    task_watch::{TaskWatcher, WatchError},
};
use hf_domain::{
    ctl::{
        caller::{GatePath, RefusalKind, marker_refusal},
        state_root::StateRoot,
    },
    task_read::AuthorizedScope,
    task_watch::{WatchReason, WatchRequest, WatchResult, WatchState},
};
use std::time::Instant;

/// Admission by the gate above, which this module alone can construct.
struct GateAdmitted(());

impl TaskAuthorityPort for GateAdmitted {
    fn prepare(&self) -> Authority {
        Authority::Authorized(AuthorizedScope::Global)
    }
}

/// Waits for a task-list invalidation. `deadline` is the operation deadline, computed once at
/// the start of the command as `start + (wait if cursor) + 2 s`; it bounds the session setup, the
/// gate and the wait alike, as the contract owner's single operation deadline does. The gate and
/// the open also respect `reads.deadline` when that is sooner.
pub fn task_list_watch(
    reads: &Reads<'_>,
    root: &StateRoot,
    request: &WatchRequest,
    deadline: Instant,
    sessions: &dyn WatchOpenPort,
) -> Result<WatchResult, ReadError> {
    if request.wait_seconds > 30 {
        return Err(wait_range());
    }
    if let Some(kind) = marker_refusal(GatePath::DirectOnly, reads.markers) {
        return Err(ReadError::Refused(kind));
    }
    // The operation deadline bounds everything the gate does, the process view included.
    let gate_deadline = reads.deadline.min(deadline);
    let bounded = Reads {
        roots: reads.roots,
        store: reads.store,
        process: reads.process,
        markers: reads.markers,
        deadline: gate_deadline,
    };
    let (marker, view) = match enter(&bounded, root, GatePath::DirectOnly)? {
        Entry::NoStore => return Ok(unavailable(WatchReason::StateMissing)),
        Entry::Store { marker, view } => (marker, view),
    };
    let session = match sessions.open(root, gate_deadline) {
        Ok(Some(session)) => session,
        Ok(None) => return Ok(unavailable(WatchReason::StateMissing)),
        Err(error) => return failed(error),
    };
    let mut observer = Observer::new(reads.process, gate_deadline);
    // A busy read here is final: the snapshot's busy timeout is the remaining deadline, so a
    // retry could not succeed within it.
    session.with_snapshot(gate_deadline, &mut |snapshot| {
        let path = GatePath::DirectOnly;
        guard(
            path,
            snapshot,
            marker,
            &view,
            Family::Complete,
            &mut observer,
        )
    })?;
    match TaskWatcher::new(GateAdmitted(()), &*session).watch(request, deadline) {
        Ok(result) => Ok(result),
        Err(error) => failed(error),
    }
}

fn wait_range() -> ReadError {
    ReadError::InvalidParams("--wait-seconds must be 0..30".to_string())
}

fn unavailable(reason: WatchReason) -> WatchResult {
    WatchResult {
        state: WatchState::Unavailable,
        cursor: None,
        reason: Some(reason),
    }
}

/// How a failed watch is reported. Only a control that cannot observe is an answer.
fn failed(error: WatchError) -> Result<WatchResult, ReadError> {
    match error {
        WatchError::InvalidCursor(message) => Err(ReadError::Coded {
            code: "task_list_watch_cursor_invalid",
            message: message.to_string(),
        }),
        WatchError::StateBusy | WatchError::DeadlineExceeded | WatchError::Cancelled => {
            Err(ReadError::Store(StoreFailure::Busy))
        }
        WatchError::StateIncompatible(failure) => Err(ReadError::Store(failure)),
        WatchError::ControlUnavailable => Ok(unavailable(WatchReason::ObservationUnavailable)),
        WatchError::Preparing | WatchError::Refused => {
            Err(ReadError::Refused(RefusalKind::Undecidable))
        }
        WatchError::InvalidWait => Err(wait_range()),
    }
}
