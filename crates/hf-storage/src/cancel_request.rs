//! Independent durable requests and original-writer fenced adoption.
use crate::{
    Error, Result, Store, connection, lifecycle_read, ownership_write,
    write_tx::{Publish, Stage},
};
use hf_domain::{
    ctl::caller::TERMINAL_STATUSES,
    ownership::{Fence, Phase},
    task_lifecycle::*,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::time::Instant;

pub(crate) const SCHEMA: &str = "CREATE TABLE cancel_requests(
 task TEXT PRIMARY KEY NOT NULL REFERENCES lifecycle_records(task),
 operation TEXT NOT NULL, attempt TEXT NOT NULL, generation TEXT NOT NULL,
 reason TEXT NOT NULL CHECK(typeof(reason)='text' AND length(CAST(reason AS BLOB)) BETWEEN 1 AND 1024),
 requested_at TEXT NOT NULL CHECK(length(CAST(requested_at AS BLOB)) BETWEEN 1 AND 128));";

impl Store {
    /// Commits only a first request; every replay/refusal rolls back without publication.
    pub fn request_cancel(
        &self,
        request: &CancelRequest,
        deadline: Instant,
    ) -> Result<CancelRequestOutcome> {
        let mut outcome = CancelRequestOutcome::UnknownTask;
        self.write_unless(deadline, Publish::Nothing, None, |tx| {
            let (result, inserted) = request_in(self, tx, request)?;
            outcome = result;
            Ok(inserted.then_some(()))
        })?;
        Ok(outcome)
    }
    /// Empty polls do not enter the write path or change any revision.
    pub fn pending_cancel_request(
        &self,
        binding: &LifecycleBinding,
        deadline: Instant,
    ) -> Result<bool> {
        ownership_write::generation(self, &binding.generation)?;
        let mut db = self.admit(deadline)?;
        let tx = db.transaction()?;
        let current = lifecycle_read::load(self, &tx, binding)?.ok_or(Error::OwnershipConflict)?;
        let pending = current.cancel.is_none() && load(&tx, binding)?.is_some();
        self.binding.check()?;
        connection::check_deadline(deadline)?;
        Ok(pending)
    }
    /// Reads the request and publishes its intent under the same exact fence and CAS.
    pub fn adopt_cancel_request(
        &self,
        binding: &LifecycleBinding,
        fence: &Fence,
        expected_revision: u64,
        deadline: Instant,
    ) -> Result<CancelAdoption> {
        ownership_write::generation(self, &binding.generation)?;
        let result = self.write_unless(
            deadline,
            Publish::Generation,
            Some(Stage::OWNERSHIP),
            |tx| {
                let mut current =
                    lifecycle_read::load(self, tx, binding)?.ok_or(Error::OwnershipConflict)?;
                ownership_write::fenced(&current.ownership, fence)?;
                if current.revision != expected_revision {
                    return Err(Error::StaleOwnership);
                }
                if current.cancel.is_some() {
                    return Ok(None);
                }
                let Some(request) = load(tx, binding)? else {
                    return Ok(None);
                };
                if current.ownership.phase != Phase::SpawnObserved || terminal_task(tx, binding)? {
                    return Err(Error::OwnershipConflict);
                }
                let intent = CancelIntent {
                    sequence: 1,
                    reason: request.reason,
                    accepted_at: request.requested_at,
                };
                crate::task_lifecycle::apply(
                    &mut current,
                    Some(fence),
                    &LifecycleDelta::CancelCommitted(intent),
                )?;
                ownership_write::persist(self, tx, &current.ownership, fence.revision, None)?;
                crate::lifecycle_write::persist(tx, &mut current)?;
                Ok(Some(current))
            },
        )?;
        Ok(result.map_or(CancelAdoption::NoRequest, |evidence| {
            CancelAdoption::Adopted(Box::new(evidence))
        }))
    }
}

pub(crate) fn request_in(
    store: &Store,
    tx: &Transaction<'_>,
    request: &CancelRequest,
) -> Result<(CancelRequestOutcome, bool)> {
    let binding = &request.binding;
    let status: Option<String> = tx.query_row(
        "SELECT status FROM task_facts WHERE id=?1 AND valid=1 AND typeof(status)='text' AND length(CAST(status AS BLOB))<=64",
        [binding.task.as_str()], |row| row.get(0),
    ).optional()?;
    let Some(status) = status else {
        return Ok((CancelRequestOutcome::UnknownTask, false));
    };
    ownership_write::generation(store, &binding.generation)?;
    let terminal = TERMINAL_STATUSES.contains(&status.as_str());
    let Some(current) = lifecycle_read::load(store, tx, binding)? else {
        return Ok((
            if terminal {
                CancelRequestOutcome::AlreadyTerminal { status }
            } else {
                CancelRequestOutcome::UnknownTask
            },
            false,
        ));
    };
    if let Some(intent) = current.cancel {
        return Ok((CancelRequestOutcome::Recorded { intent, status }, false));
    }
    let previous = load(tx, binding)?;
    if !terminal && let Some(previous) = previous {
        return Ok((CancelRequestOutcome::AlreadyRequested(previous), false));
    }
    if terminal {
        return Ok((CancelRequestOutcome::AlreadyTerminal { status }, false));
    }
    if current.ownership.phase != Phase::SpawnObserved {
        return Ok((CancelRequestOutcome::UnknownTask, false));
    }
    validate(request)?;
    store.check_bounds(1, request.reason.len() + request.requested_at.len() + 160)?;
    tx.execute("INSERT INTO cancel_requests(task,operation,attempt,generation,reason,requested_at) VALUES(?1,?2,?3,?4,?5,?6)",params![binding.task.as_str(),binding.operation.as_str(),binding.attempt.as_str(),binding.generation.as_str(),request.reason,request.requested_at])?;
    Ok((CancelRequestOutcome::Requested(request.clone()), true))
}

fn terminal_task(db: &Connection, binding: &LifecycleBinding) -> Result<bool> {
    let status: Option<Option<String>> = db.query_row(
        "SELECT CASE WHEN typeof(status)='text' AND length(CAST(status AS BLOB))<=64 THEN status END FROM task_facts WHERE id=?1",
        [binding.task.as_str()], |row| row.get(0),
    ).optional()?;
    match status {
        None => Ok(false),
        Some(None) => Err(Error::InvalidOwnership),
        Some(Some(status)) => Ok(TERMINAL_STATUSES.contains(&status.as_str())),
    }
}

pub(crate) fn load(db: &Connection, binding: &LifecycleBinding) -> Result<Option<CancelRequest>> {
    // Check byte budgets before allocating row text, including malformed fixture rows.
    let valid: Option<bool> = db.query_row("SELECT typeof(operation)='text' AND length(CAST(operation AS BLOB))=32 AND typeof(attempt)='text' AND length(CAST(attempt AS BLOB))=32 AND typeof(generation)='text' AND length(CAST(generation AS BLOB))=32 AND typeof(reason)='text' AND length(CAST(reason AS BLOB)) BETWEEN 1 AND 1024 AND typeof(requested_at)='text' AND length(CAST(requested_at AS BLOB)) BETWEEN 1 AND 128 FROM cancel_requests WHERE task=?1",[binding.task.as_str()],|row| row.get(0)).optional()?;
    if valid == Some(false) {
        return Err(Error::InvalidOwnership);
    }
    if valid.is_none() {
        return Ok(None);
    }
    let (operation, attempt, generation, reason, requested_at): (String,String,String,String,String) = db.query_row("SELECT operation,attempt,generation,reason,requested_at FROM cancel_requests WHERE task=?1",[binding.task.as_str()],|row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)))?;
    if operation != binding.operation.as_str()
        || attempt != binding.attempt.as_str()
        || generation != binding.generation.as_str()
    {
        return Err(Error::StaleOwnership);
    }
    let request = CancelRequest {
        binding: binding.clone(),
        reason,
        requested_at,
    };
    validate(&request)?;
    Ok(Some(request))
}

fn validate(request: &CancelRequest) -> Result<()> {
    if request.reason != "user_requested"
        || request.requested_at.len() > 128
        || request.requested_at.as_bytes().get(10) != Some(&b'T')
        || !request.requested_at.ends_with('Z')
        || hf_domain::timestamp::parse_micros(&request.requested_at).is_none()
    {
        return Err(Error::InvalidOwnership);
    }
    Ok(())
}
