//! The reporting binding of one canonical task, read under the status gate.
use super::{
    ReadError, Reads,
    gate::{Entry, Family, Observer, enter, guard},
};
use hf_domain::{
    ctl::{caller::GatePath, state_root::StateRoot},
    survivor::ReportingBinding,
    task_read::TaskId,
};

/// Reads the binding in a fresh snapshot behind the same guard as `status` (managed path,
/// complete caller family). `None` means no store exists; a refusal or a store failure is
/// an error the caller turns into an omitted report.
pub fn reporting_binding(
    reads: &Reads<'_>,
    root: &StateRoot,
    id: &TaskId,
) -> Result<Option<ReportingBinding>, ReadError> {
    let (marker, view) = match enter(reads, root, GatePath::Managed)? {
        Entry::NoStore => return Ok(None),
        Entry::Store { marker, view } => (marker, view),
    };
    let mut observer = Observer::new(reads.process, reads.deadline);
    let mut out = None;
    reads
        .store
        .with_snapshot(root, reads.deadline, &mut |snapshot| {
            guard(
                GatePath::Managed,
                snapshot,
                marker,
                &view,
                Family::Complete,
                &mut observer,
            )?;
            out = snapshot.reporting_binding(id);
            Ok(())
        })?;
    Ok(out)
}
