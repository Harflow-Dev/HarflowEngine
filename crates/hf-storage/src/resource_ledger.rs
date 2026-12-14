//! Internal bounded capacity-one persistence. No task execution follows a result.
use crate::{
    Error, Result, Store, connection, resource_rows,
    write_tx::{Publish, Stage},
};
use hf_application::resource_ledger as rules;
use hf_domain::{
    ownership::Id,
    resource_ledger::{
        Binding, Fence, ReleaseEvidence, Reservation, ResourceNames, Snapshot, Transition,
    },
};
use std::time::Instant;

impl Store {
    fn resource_root(&self) -> Result<Id> {
        Id::new(self.identity.generation.clone()).map_err(|_| Error::MalformedResourceLedger)
    }

    fn resource_bound(&self, binding: &Binding) -> Result<()> {
        if binding.root != self.resource_root()? {
            return Err(Error::ResourceLedger(
                hf_domain::resource_ledger::Error::RootMismatch,
            ));
        }
        Ok(())
    }

    fn resource_plan<T>(
        &self,
        deadline: Instant,
        plan: impl FnOnce(&Snapshot) -> Result<(Snapshot, T)>,
    ) -> Result<T> {
        let root = self.resource_root()?;
        let mut result = None;
        let committed = self.write_unless(
            deadline,
            Publish::Nothing,
            Some(Stage::RESOURCE_LEDGER),
            |tx| {
                let before = resource_rows::load(tx, &root, deadline)?;
                let (after, value) = plan(&before)?;
                let changed = before != after;
                if changed {
                    resource_rows::save(tx, &before, &after, deadline)?;
                }
                result = Some(value);
                Ok(changed.then_some(()))
            },
        )?;
        connection::check_deadline(deadline).map_err(|error| {
            if committed.is_some() {
                Error::CommitOutcomeUnknown
            } else {
                error
            }
        })?;
        result.ok_or(Error::MalformedResourceLedger)
    }

    /// Atomically inserts a caller-known ID and plans grants. An uncertain commit
    /// is returned as `CommitOutcomeUnknown`; it supplies no grant or retry authority.
    pub fn resource_acquire(
        &self,
        binding: &Binding,
        names: &ResourceNames,
        deadline: Instant,
    ) -> Result<Reservation> {
        self.resource_bound(binding)?;
        self.resource_plan(deadline, |before| {
            let after = rules::acquire(before, binding.clone(), names.clone())
                .map_err(Error::ResourceLedger)?;
            let row = rules::lookup(&after, binding)
                .cloned()
                .ok_or(Error::MalformedResourceLedger)?;
            Ok((after, row))
        })
    }

    /// An explicit grant pass; an unchanged plan publishes no commit sequence.
    pub fn resource_grant(&self, deadline: Instant) -> Result<Snapshot> {
        self.resource_plan(deadline, |before| {
            let after = rules::grant(before).map_err(Error::ResourceLedger)?;
            Ok((after.clone(), after))
        })
    }

    /// Final queue poll and conditional withdrawal in one transaction.
    pub fn resource_withdraw(&self, fence: &Fence, deadline: Instant) -> Result<Transition> {
        self.resource_bound(&fence.binding)?;
        self.resource_plan(deadline, |before| {
            let transition = rules::withdraw(before, fence).map_err(Error::ResourceLedger)?;
            Ok((transition.snapshot.clone(), transition))
        })
    }

    /// Trusted internal evidence must already be qualified outside this transaction.
    /// Its exact reservation/owner/root/attempt/sequence/revision is rechecked here.
    pub fn resource_release(
        &self,
        evidence: &ReleaseEvidence,
        deadline: Instant,
    ) -> Result<Transition> {
        self.resource_bound(&evidence.fence.binding)?;
        self.resource_plan(deadline, |before| {
            let transition = rules::release(before, evidence).map_err(Error::ResourceLedger)?;
            Ok((transition.snapshot.clone(), transition))
        })
    }

    /// Bounded exact-owner/attempt/root lookup. Absence after an uncertain commit
    /// establishes no authority to enqueue again or start execution.
    pub fn resource_lookup(
        &self,
        binding: &Binding,
        deadline: Instant,
    ) -> Result<Option<Reservation>> {
        self.resource_bound(binding)?;
        let mut db = self.admit(deadline)?;
        crate::fence::check(self.binding.root(), &self.identity.generation)?;
        let watermark = crate::watermark::read(self.binding.root(), &self.identity.generation)?;
        let tx = db.transaction()?;
        crate::watermark::not_ahead(watermark, &tx)?;
        let snapshot = resource_rows::load(&tx, &self.resource_root()?, deadline)?;
        let result = rules::lookup(&snapshot, binding).cloned();
        self.binding.check()?;
        connection::check_deadline(deadline)?;
        Ok(result)
    }
}
