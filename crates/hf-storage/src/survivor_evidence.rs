//! Optional reporting evidence, published by the original task writer.
use crate::{Error, Result, Store, TaskSnapshot, lifecycle_read, ownership_write};
use hf_domain::{
    ownership::Phase, process::ProcessIdentity, task_lifecycle::LifecycleEvidence,
    task_read::TaskId,
};
use rusqlite::{OptionalExtension, params};
use std::time::Instant;

const MAX_PAYLOAD: usize = 16_000;
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS task_survivor_evidence(
    task TEXT PRIMARY KEY NOT NULL REFERENCES lifecycle_records(task) ON DELETE CASCADE,
    operation TEXT NOT NULL,
    attempt TEXT NOT NULL,
    generation TEXT NOT NULL,
    payload BLOB NOT NULL CHECK(typeof(payload)='blob' AND length(payload) BETWEEN 1 AND 16000)
)";

impl Store {
    /// Record a validated report for the exact spawned attempt. This commit
    /// participates in the store watermark without invalidating task-list pages
    /// or advancing lifecycle and ownership revisions.
    pub fn record_survivor_evidence(
        &self,
        current: &LifecycleEvidence,
        payload: &[u8],
        deadline: Instant,
    ) -> Result<()> {
        if payload.is_empty() || payload.len() > MAX_PAYLOAD {
            return Err(Error::LimitExceeded);
        }
        self.check_bounds(1, payload.len())?;
        let binding = &current.binding;
        ownership_write::generation(self, &binding.generation)?;
        self.commit(deadline, crate::write_tx::Publish::Nothing, None, |tx| {
            crate::ownership_schema::check(tx, &self.identity().generation)?;
            let found = lifecycle_read::load(self, tx, binding)?.ok_or(Error::OwnershipConflict)?;
            if &found != current || found.ownership.fence().is_none() {
                return Err(Error::StaleOwnership);
            }
            if !matches!(
                found.ownership.phase,
                Phase::SpawnObserved | Phase::AcceptanceRecorded
            ) || found.ownership.child.is_none()
                || !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM task_facts WHERE id=?1 AND valid=1 AND status='running')",
                    [binding.task.as_str()],
                    |row| row.get::<_, bool>(0),
                )?
            {
                return Err(Error::OwnershipConflict);
            }
            tx.execute_batch(SCHEMA)?;
            let changed = tx.execute(
                "INSERT INTO task_survivor_evidence(task,operation,attempt,generation,payload)
                 VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT(task) DO UPDATE SET payload=excluded.payload
                 WHERE operation=excluded.operation AND attempt=excluded.attempt
                   AND generation=excluded.generation",
                params![
                    binding.task.as_str(),
                    binding.operation.as_str(),
                    binding.attempt.as_str(),
                    binding.generation.as_str(),
                    payload
                ],
            )?;
            if changed != 1 {
                return Err(Error::StaleOwnership);
            }
            Ok(())
        })
    }
}

impl TaskSnapshot<'_> {
    /// Roots written before reporting support have no report table. Read the
    /// matching attempt inside the current authorized status snapshot.
    pub fn survivor_evidence(&self, task: &TaskId) -> Result<Option<SurvivorEvidence>> {
        self.step()?;
        let exists: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                           WHERE type='table' AND name='task_survivor_evidence')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        self.step()?;
        let payload = self
            .db
            .query_row(
                "SELECT CASE WHEN typeof(e.payload)='blob' AND length(e.payload) BETWEEN 1 AND ?3
                         THEN e.payload END, l.attempt,
                         CASE WHEN typeof(o.child)='text' AND length(o.child)<=128 THEN o.child END
             FROM task_survivor_evidence e
             JOIN lifecycle_records l
               ON l.task=e.task AND l.operation=e.operation AND l.attempt=e.attempt
               AND l.generation=e.generation
             JOIN ownership_records o ON o.operation=l.operation AND o.attempt=l.attempt AND o.generation=l.generation
             WHERE e.task=?1 AND e.generation=?2",
                params![task.as_str(), self.context.identity.generation, MAX_PAYLOAD as i64],
                |row| Ok((row.get::<_, Option<Vec<u8>>>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<String>>(2)?)),
            )
            .optional()?;
        let Some((Some(bytes), attempt, Some(child))) = payload else {
            return Ok(None);
        };
        self.context.check_bounds(1, bytes.len())?;
        Ok(Some(SurvivorEvidence {
            bytes,
            attempt,
            child: crate::ownership_codec::decode_process(&child)?,
        }))
    }
}

pub struct SurvivorEvidence {
    pub bytes: Vec<u8>,
    pub attempt: String,
    pub child: ProcessIdentity,
}
