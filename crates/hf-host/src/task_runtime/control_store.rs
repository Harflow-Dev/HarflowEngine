//! Narrow read-only adapter for control id resolution and recorded process liveness.
use hf_application::ctl::{
    task_control::{ControlFailure, ControlSnapshotPort},
    task_reads::{ReadError, StoreFailure},
};
use hf_domain::{
    ctl::{
        inspect::{InspectReason, InspectStatus},
        task_rows::{ProcessRecord, TaskSummary},
    },
    task_read::{Lookup, TaskId},
};
pub(super) struct Snapshot<'a, 'b>(pub(super) &'a hf_storage::TaskSnapshot<'b>);
pub(super) fn failure(error: hf_storage::Error) -> ControlFailure {
    ControlFailure::Read(ReadError::Store(store_failure(error)))
}
pub(super) fn private_root(
    root: &hf_domain::ctl::state_root::StateRoot,
    hold: &hf_storage::RootHold,
) -> Result<hf_platform::task_runtime::raw::PrivateRoot, ControlFailure> {
    use hf_platform::task_runtime::raw::{PrivateRootError, open_private_root, private_root_error};
    let private = open_private_root(std::path::Path::new(root.as_str())).map_err(|error| {
        let message = if private_root_error(&error) == PrivateRootError::LooseMode {
            format!("State root {} allows group or other access; it must be a directory owned by the current user with no group or other permissions. No cancellation request was recorded.",root.as_str())
        } else {
            format!("State root {} must be an existing, non-symlinked directory at its canonical path, owned by the current user, with no group or other permissions. No cancellation request was recorded.",root.as_str())
        };
        ControlFailure::Refused(message)
    })?;
    if private.identity() != &hold.source_stamp().root {
        return Err(failure(hf_storage::Error::Replaced));
    }
    hold.revalidate().map_err(failure)?;
    Ok(private)
}
fn store_failure(error: hf_storage::Error) -> StoreFailure {
    if matches!(
        error,
        hf_storage::Error::Busy | hf_storage::Error::DeadlineExceeded
    ) {
        return StoreFailure::Busy;
    }
    let reason = match hf_storage::ReadRefusal::from(&error) {
        hf_storage::ReadRefusal::UnsupportedLayout => InspectReason::UnsupportedLayout,
        hf_storage::ReadRefusal::FutureSchema => InspectReason::NewerStore,
        hf_storage::ReadRefusal::ForeignStore => InspectReason::ForeignStore,
        hf_storage::ReadRefusal::RecoveryInterrupted => InspectReason::RecoveryInterrupted,
        _ => InspectReason::InfrastructureUnavailable,
    };
    StoreFailure::Incompatible {
        reason,
        message: if reason == InspectReason::InfrastructureUnavailable {
            "Task history cannot be read".into()
        } else {
            reason.message(InspectStatus::Incompatible)
        },
    }
}
impl ControlSnapshotPort for Snapshot<'_, '_> {
    fn lookup(&self, id: &TaskId) -> Result<Lookup, StoreFailure> {
        self.0.lookup(id).map_err(store_failure)
    }
    fn summaries(&self, ids: &[TaskId]) -> Result<Vec<TaskSummary>, StoreFailure> {
        self.0.summaries(ids).map_err(store_failure)
    }
    fn process(&self, id: &TaskId) -> Result<Option<Option<ProcessRecord>>, StoreFailure> {
        self.0
            .record(id)
            .map(|record| record.map(|record| record.process))
            .map_err(store_failure)
    }
}
