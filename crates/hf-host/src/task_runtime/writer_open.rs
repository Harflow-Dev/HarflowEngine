//! Original-writer immutable admission for legacy and explicitly typed fixtures.
use super::*;
use hf_application::task_runtime::InitialIntentValidator;
impl Writer {
    /// A new writer validates the immutable prepared bytes and actual direct owner.
    /// This does not claim, accept or spawn anything.
    pub fn open(
        hold: HeldRoot,
        request: &PreparedRequest,
        owner: &OwnerClaim,
        deadline: Instant,
    ) -> Result<Self, Error> {
        Self::open_admitted(
            hold,
            request,
            owner,
            deadline,
            crate::task_runtime::idle_admission::Admission::default(),
        )
    }
    #[cfg(test)]
    pub(in crate::task_runtime) fn open_fixture_idle(
        hold: HeldRoot,
        request: &PreparedRequest,
        owner: &OwnerClaim,
        deadline: Instant,
        policy: hf_domain::task_runtime::FixtureIdlePolicy,
    ) -> Result<Self, Error> {
        Self::open_admitted(
            hold,
            request,
            owner,
            deadline,
            crate::task_runtime::idle_admission::Admission(Some(policy)),
        )
    }
    fn open_admitted(
        hold: HeldRoot,
        request: &PreparedRequest,
        owner: &OwnerClaim,
        deadline: Instant,
        admission: crate::task_runtime::idle_admission::Admission,
    ) -> Result<Self, Error> {
        if hf_platform::process::current_parent_identity().as_ref() != Some(&owner.process) {
            return Err(Error::Refused);
        }
        let invitation = admission.decode(&request.payload)?;
        if &invitation.source != hold.source() {
            return Err(Error::Refused);
        }
        let owner_chain =
            crate::task_runtime::caller_evidence::observe(owner.process.pid(), deadline)?;
        if owner_chain.chain.first().map(|link| &link.identity) != Some(&owner.process)
            || owner_chain.chain.get(1).map(|link| &link.identity) != Some(&invitation.dispatcher)
            || owner_chain.chain.get(2).map(|link| &link.identity) != Some(&invitation.caller)
        {
            return Err(Error::Refused);
        }
        let store = hold.open_writer_store(deadline)?;
        match admission.0 {
            None => crate::task_runtime::owner_entry::validate_dispatcher(
                &store,
                request,
                &invitation,
                deadline,
            )?,
            Some(_) => crate::task_runtime::owner_entry::validate_dispatcher_admitted(
                &store,
                request,
                &invitation,
                deadline,
                admission,
            )?,
        }
        let intent = store
            .read_launch_intent(&invitation.binding, deadline)?
            .ok_or(Error::Refused)?;
        admission
            .validate(request, &intent.create)
            .map_err(|_| Error::Refused)?;
        let evidence = store
            .read_lifecycle(&invitation.binding, deadline)?
            .ok_or(Error::Refused)?;
        if intent.preparation != *request
            || evidence.ownership.request != *request
            || evidence.ownership.phase != Phase::Prepared
            || evidence.revision != 0
            || evidence.ownership.owner.is_some()
            || evidence.ownership.child.is_some()
            || evidence.cancel.is_some()
        {
            return Err(Error::Refused);
        }
        hold.revalidate()?;
        if crate::task_runtime::caller_evidence::observe(owner.process.pid(), deadline)?
            != owner_chain
        {
            return Err(Error::Refused);
        }
        Ok(Self {
            store,
            evidence,
            hold,
            poisoned: false,
            admission,
            idle: idle_maintenance::Cadence::new(),
        })
    }
}
