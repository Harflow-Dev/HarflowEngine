//! Sole-writer transaction spine. Errors poison permanently; handles remain retained.
use super::{Error, HeldRoot, idle_maintenance};
use hf_application::{
    task_lifecycle::DurableCaptureAdmission,
    task_runtime::{AcceptanceAdmission, PreAgentRefusalAdmission},
};
use hf_domain::{
    ownership::{OwnerClaim, Phase, PreparedRequest},
    process::ProcessIdentity,
    task_lifecycle::{LifecycleDelta, LifecycleEvidence},
    task_runtime::AcceptanceReadiness,
};
use hf_storage::{
    LifecycleEventPublication, MAINTENANCE_BUDGET, Store, TaskCreate, TerminalPublication,
};
use std::time::Instant;
#[path = "writer_open.rs"]
mod admission;

pub struct Writer {
    // Store/raw must close before the root exclusion; no transport owns this connection.
    store: Store,
    evidence: LifecycleEvidence,
    pub(super) hold: HeldRoot,
    poisoned: bool,
    pub(super) admission: super::idle_admission::Admission,
    idle: idle_maintenance::Cadence,
}
impl Writer {
    pub fn evidence(&self) -> &LifecycleEvidence {
        &self.evidence
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
    pub(super) fn can_close_on_owner_loss(&self) -> bool {
        !self.poisoned && !self.store.is_poisoned()
    }
    /// Consuming close: keep the writer's own hold until its Store has closed.
    pub(super) fn close(self) {
        let Self {
            store,
            evidence,
            hold,
            poisoned: _,
            admission: _,
            idle: _,
        } = self;
        drop(store);
        drop(evidence);
        drop(hold);
    }
    pub fn poison(&mut self) {
        self.poisoned = true;
    }
    /// One idle WAL maintenance call when its cadence is due; a no-op on a poisoned writer.
    /// A failure that leaves the writer's own state uncertain is returned so that the
    /// caller discards the writer; any other outcome is recorded by the store and paced.
    pub(super) fn maintain_idle(&mut self, now: Instant) -> Result<(), Error> {
        if self.poisoned {
            return Ok(());
        }
        let store = &self.store;
        idle_maintenance::step(&mut self.idle, now, || {
            #[cfg(test)]
            if let Some(outcome) = super::seams::idle_outcome() {
                return outcome;
            }
            store.maintain_wal(Instant::now() + MAINTENANCE_BUDGET)
        })
    }
    /// The call after the terminal acknowledgement. Its outcome never changes the exit
    /// code; a poisoning failure is recorded on the writer, not escalated.
    pub(super) fn maintain_final(&mut self) {
        if !self.poisoned && idle_maintenance::finish(&self.store) {
            self.poisoned = true;
        }
    }
    /// The store has recorded that copies were interrupted often enough to enter the long
    /// backoff (the supported envelope was exceeded).
    pub fn wal_envelope_exceeded(&self) -> bool {
        self.store.wal_envelope_exceeded()
    }
    fn begin(&mut self) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        // Mark uncertain before the first effect, including root revalidation failure.
        self.poisoned = true;
        self.hold.revalidate()
    }
    fn committed(&mut self, result: hf_storage::Result<LifecycleEvidence>) -> Result<(), Error> {
        let next = result?;
        if next.binding != self.evidence.binding || next.revision != self.evidence.revision + 1 {
            return Err(Error::Poisoned);
        }
        self.hold.revalidate()?;
        self.evidence = next;
        self.poisoned = false;
        Ok(())
    }
    pub fn claim(&mut self, owner: OwnerClaim, deadline: Instant) -> Result<(), Error> {
        self.begin()?;
        if hf_platform::process::current_parent_identity().as_ref() != Some(&owner.process) {
            return Err(Error::Refused);
        }
        let result = self.store.apply_lifecycle(
            &self.evidence.binding,
            None,
            self.evidence.revision,
            &LifecycleDelta::OwnerClaimed(owner),
            deadline,
        );
        self.committed(result)
    }
    pub(super) fn publish_survivors(
        &mut self,
        bytes: &[u8],
        deadline: Instant,
    ) -> Result<hf_domain::task_runtime::WriterOutcome, Error> {
        use hf_domain::task_runtime::WriterOutcome;
        use hf_storage::Error as StoreError;
        let child = self
            .evidence
            .ownership
            .child
            .as_ref()
            .ok_or(Error::Refused)?;
        if !hf_interfaces::survivor::archive_matches(
            bytes,
            child,
            self.evidence.binding.attempt.as_str(),
        ) {
            return Err(Error::Refused);
        }
        self.begin()?;
        let outcome = match self
            .store
            .record_survivor_evidence(&self.evidence, bytes, deadline)
        {
            Ok(()) => WriterOutcome::Plain,
            // Store::commit maps commit and durability failures separately.
            Err(
                StoreError::Busy
                | StoreError::DeadlineExceeded
                | StoreError::LimitExceeded
                | StoreError::Sqlite(_),
            ) if !self.store.is_poisoned() => WriterOutcome::SurvivorSkipped,
            Err(error) => return Err(error.into()),
        };
        self.hold.revalidate()?;
        self.poisoned = false;
        Ok(outcome)
    }
    pub fn publish_spawn(
        &mut self,
        task: &TaskCreate,
        child: &ProcessIdentity,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.begin()?;
        let fence = self.evidence.ownership.fence().ok_or(Error::Refused)?;
        let publication = hf_storage::SpawnPublication {
            task,
            child,
            projection: &self.admission,
        };
        let result = self.store.publish_launch_spawn(
            &self.evidence.binding,
            &fence,
            self.evidence.revision,
            &publication,
            deadline,
        );
        self.committed(result)
    }
    pub fn accept(
        &mut self,
        readiness: &AcceptanceReadiness,
        admission: &dyn AcceptanceAdmission,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.begin()?;
        let fence = self.evidence.ownership.fence().ok_or(Error::Refused)?;
        let result = self.store.record_launch_acceptance(
            &self.evidence.binding,
            &fence,
            self.evidence.revision,
            readiness,
            admission,
            deadline,
        );
        self.committed(result)
    }
    pub fn publish_capture(
        &mut self,
        observation: &hf_domain::task_lifecycle::ExecutionObservation,
        events: &[hf_storage::EventAppend],
        admission: &dyn DurableCaptureAdmission,
        quota: Option<&dyn hf_application::quota_capture::QuotaCaptureAdmission>,
        session: Option<hf_storage::SessionPublication<'_>>,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.begin()?;
        let fence = self.evidence.ownership.fence().ok_or(Error::Refused)?;
        let publication = LifecycleEventPublication {
            session,
            events,
            capture: admission,
            quota,
        };
        let result = self.store.apply_lifecycle_events(
            &self.evidence.binding,
            Some(&fence),
            self.evidence.revision,
            &LifecycleDelta::ObservationCommitted(observation.clone()),
            &publication,
            deadline,
        );
        self.committed(result)
    }
    /// Only an observed pending request enters the permanent write poison guard.
    pub fn poll_cancel(
        &mut self,
        deadline: Instant,
    ) -> Result<hf_domain::task_runtime::WriterOutcome, Error> {
        use hf_domain::{task_lifecycle::CancelAdoption, task_runtime::WriterOutcome};
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        #[cfg(test)]
        super::seams::writer_poll(super::seams::WriterPollStage::BeforeRead, self.poisoned)?;
        if !self
            .store
            .pending_cancel_request(&self.evidence.binding, deadline)?
        {
            return Ok(WriterOutcome::NoRequest);
        }
        self.begin()?;
        #[cfg(test)]
        super::seams::writer_poll(super::seams::WriterPollStage::BeforeAdopt, self.poisoned)?;
        let fence = self.evidence.ownership.fence().ok_or(Error::Refused)?;
        let adoption = self.store.adopt_cancel_request(
            &self.evidence.binding,
            &fence,
            self.evidence.revision,
            deadline,
        )?;
        let CancelAdoption::Adopted(evidence) = adoption else {
            return Err(Error::Poisoned);
        };
        self.committed(Ok(*evidence))?;
        Ok(WriterOutcome::Adopted)
    }
    pub(super) fn idle_cancel_clear(&self, deadline: Instant) -> Result<bool, Error> {
        if self.poisoned || self.store.is_poisoned() || self.evidence.cancel.is_some() {
            return Ok(false);
        }
        Ok(!self
            .store
            .pending_cancel_request(&self.evidence.binding, deadline)?)
    }
    pub fn finish(
        &mut self,
        publication: &TerminalPublication<'_>,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.begin()?;
        let fence = self.evidence.ownership.fence().ok_or(Error::Refused)?;
        let result = self.store.publish_task_terminal(
            &self.evidence.binding,
            &fence,
            self.evidence.revision,
            publication,
            deadline,
        );
        self.committed(result)
    }
    pub(super) fn finish_eof_result(
        &mut self,
        publication: &TerminalPublication<'_>,
        eof: &hf_storage::EofResultPublication<'_>,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.begin()?;
        let fence = self.evidence.ownership.fence().ok_or(Error::Refused)?;
        let result = self.store.publish_task_terminal_eof_result(
            &self.evidence.binding,
            &fence,
            self.evidence.revision,
            publication,
            eof,
            deadline,
        );
        self.committed(result)
    }
    pub(super) fn finish_incidental(
        &mut self,
        publication: &TerminalPublication<'_>,
        admission: &dyn hf_application::task_runtime::IncidentalStopAdmission,
        deadline: Instant,
    ) -> Result<bool, Error> {
        self.begin()?;
        let fence = self.evidence.ownership.fence().ok_or(Error::Refused)?;
        let result = self.store.publish_task_terminal_incidental(
            &self.evidence.binding,
            &fence,
            self.evidence.revision,
            publication,
            admission,
            deadline,
        )?;
        if let Some(next) = result {
            self.committed(Ok(next))?;
            Ok(true)
        } else {
            self.hold.revalidate()?;
            self.poisoned = false;
            Ok(false)
        }
    }
    pub(super) fn finish_natural(
        &mut self,
        publication: &TerminalPublication<'_>,
        admission: &dyn hf_application::task_runtime::NaturalResultAdmission,
        deadline: Instant,
    ) -> Result<bool, Error> {
        self.begin()?;
        let fence = self.evidence.ownership.fence().ok_or(Error::Refused)?;
        let result = self.store.publish_task_terminal_natural(
            &self.evidence.binding,
            &fence,
            self.evidence.revision,
            publication,
            admission,
            deadline,
        )?;
        if let Some(next) = result {
            self.committed(Ok(next))?;
            Ok(true)
        } else {
            self.hold.revalidate()?;
            self.poisoned = false;
            Ok(false)
        }
    }
    pub fn not_started(
        &mut self,
        reason: &str,
        admission: &dyn PreAgentRefusalAdmission,
        deadline: Instant,
    ) -> Result<(), Error> {
        self.begin()?;
        let fence = self.evidence.ownership.fence();
        let result = self.store.record_launch_not_started(
            &self.evidence.binding,
            fence.as_ref(),
            self.evidence.revision,
            reason,
            admission,
            deadline,
        );
        self.committed(result)
    }
}
