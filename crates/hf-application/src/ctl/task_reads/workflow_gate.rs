//! The caller gate of the workflow definition reads: the managed-read gate, applied before
//! any definition is read.
use super::{
    ReadError, Reads,
    gate::{Entry, Family, Observer, enter, guard},
};
use hf_domain::ctl::{caller::GatePath, state_root::StateRoot};

/// What the gate decided about the root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    /// The root holds no store: the catalog is empty and nothing may be created.
    NoStore,
    /// The caller may read the store's definitions.
    Admitted,
}

/// Classifies the root, applies the marker rule and the detected caller class of
/// `GatePath::Managed`, as `list` does, and reads no task.
pub fn workflow_read_gate(reads: &Reads<'_>, root: &StateRoot) -> Result<Admission, ReadError> {
    let (marker, view) = match enter(reads, root, GatePath::Managed)? {
        Entry::NoStore => return Ok(Admission::NoStore),
        Entry::Store { marker, view } => (marker, view),
    };
    let mut observer = Observer::new(reads.process, reads.deadline);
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
            )
        })?;
    Ok(Admission::Admitted)
}
