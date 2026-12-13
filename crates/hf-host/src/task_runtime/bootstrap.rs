use super::Error;
use hf_domain::{
    ownership::PreparedRequest,
    task_lifecycle::{LifecycleBinding, LifecycleEvidence},
    task_runtime::{LaunchIntentCreate, ProductionInvitation},
};
use hf_platform::task_runtime::raw::RawRootHold;
use hf_storage::{Limits, RootHold, Store, WriterOptions};
use std::{
    io,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

/// Shared only inside one process; never transports a connection across spawn.
#[derive(Clone)]
pub struct HeldRoot {
    root: PathBuf,
    hold: Rc<RootHold>,
}
impl HeldRoot {
    /// Acquired before version probing or writer bootstrap. The original lease stays held.
    pub fn open(
        root: &Path,
        invitation: &ProductionInvitation,
        deadline: Instant,
    ) -> Result<Self, Error> {
        let hold = RootHold::open(root, deadline, hf_platform::lease::shared())?;
        if hold.source_stamp() != &invitation.source {
            return Err(Error::Refused);
        }
        hold.revalidate()?;
        Ok(Self {
            root: root.to_owned(),
            hold: Rc::new(hold),
        })
    }
    pub fn revalidate(&self) -> Result<(), Error> {
        self.hold.revalidate().map_err(Error::Storage)
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn source(&self) -> &hf_domain::recovery::SourceStamp {
        self.hold.source_stamp()
    }
    /// The owner's validation open: `Suppressed`, so it never checkpoints, and a busy
    /// `io.lock` is retried until `IO_RESERVE` before `deadline`.
    pub(super) fn open_validation_store(&self, deadline: Instant) -> Result<Store, Error> {
        let cutoff = deadline
            .checked_sub(hf_storage::IO_RESERVE)
            .unwrap_or_else(Instant::now);
        self.open_validation_store_until(deadline, cutoff)
    }
    /// Dispatcher T0 (and the owner's validation open): `Suppressed`, polling `io.lock`
    /// until `cutoff` for the open and for the commit made through the handle.
    pub(super) fn open_validation_store_until(
        &self,
        deadline: Instant,
        cutoff: Instant,
    ) -> Result<Store, Error> {
        self.open_store(deadline, super::store_options::validation(cutoff))
    }
    /// The task writer's handle, held for the task: `Owner` with idle maintenance.
    pub(super) fn open_writer_store(&self, deadline: Instant) -> Result<Store, Error> {
        let options = super::store_options::writer();
        #[cfg(test)]
        let options = super::seams::writer_options(options);
        self.open_store(deadline, options)
    }
    fn open_store(&self, deadline: Instant, options: WriterOptions) -> Result<Store, Error> {
        self.revalidate()?;
        let store = Store::open_with(
            &self.root,
            Limits::default(),
            deadline,
            hf_platform::lease::shared(),
            options,
        )?;
        if store.identity().generation != self.source().generation.as_str() {
            return Err(Error::Refused);
        }
        self.revalidate()?;
        Ok(store)
    }
}
impl RawRootHold for HeldRoot {
    fn validate(&self, binding: &LifecycleBinding) -> io::Result<()> {
        if binding.generation != self.source().generation {
            return Err(io::Error::other("raw root generation refused"));
        }
        self.revalidate()
            .map_err(|_| io::Error::other("raw original root changed"))
    }
}
/// Exactly one private T0. A failure is not permission to prepare again.
/// The caller must have completed option/caller admission before opening this seam.
/// A busy `io.lock` is retried before any effect until `cutoff` (never past `deadline`).
/// `Storage(Busy)` and `Storage(DeadlineExceeded)` come only from before the transaction
/// begins, so nothing was recorded.
pub fn prepare(
    hold: &HeldRoot,
    request: &PreparedRequest,
    intent: &LaunchIntentCreate,
    deadline: Instant,
    cutoff: Instant,
) -> Result<LifecycleEvidence, Error> {
    let invitation = hf_interfaces::task_runtime::decode_production_invitation_with(
        &hf_storage::Sha256Digest,
        &request.payload,
    )
    .map_err(|_| Error::Refused)?;
    if &invitation.invitation.source != hold.source() {
        return Err(Error::Refused);
    }
    let store = hold.open_validation_store_until(deadline, cutoff)?;
    let evidence = store.prepare_launch_intent(
        request,
        intent,
        &hf_interfaces::task_runtime::LaunchValidator {
            digest: &hf_storage::Sha256Digest,
        },
        deadline,
    )?;
    hold.revalidate()?;
    Ok(evidence)
}

#[cfg(test)]
#[path = "bootstrap_tests.rs"]
mod tests;

/// Explicit isolated-fixture T0; the normal prepare path remains v2-only.
#[cfg(test)]
pub(super) fn prepare_fixture_idle(
    hold: &HeldRoot,
    request: &PreparedRequest,
    intent: &LaunchIntentCreate,
    deadline: Instant,
    cutoff: Instant,
    policy: hf_domain::task_runtime::FixtureIdlePolicy,
) -> Result<LifecycleEvidence, Error> {
    let admission = super::idle_admission::Admission::Fixture(policy);
    let invitation = admission.decode(&request.payload)?;
    if &invitation.source != hold.source() {
        return Err(Error::Refused);
    }
    let store = hold.open_validation_store_until(deadline, cutoff)?;
    let evidence = store.prepare_launch_intent(request, intent, &admission, deadline)?;
    hold.revalidate()?;
    Ok(evidence)
}
