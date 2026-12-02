//! Optional reporting evidence, published by the original task writer.
use crate::{Error, Result, Store, TaskSnapshot, lifecycle_read, ownership_write};
use hf_domain::{
    ownership::Phase,
    survivor::{ReportingBinding, ReportingContext},
    task_lifecycle::LifecycleEvidence,
    task_read::TaskId,
};
use rusqlite::{OptionalExtension, params, types::Value};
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
    /// The reporting binding of one task in the current store generation, read in this
    /// snapshot. A binding is the lifecycle record joined to its ownership record on the
    /// same operation, attempt and generation with a recorded child, in any phase.
    /// Roots written before reporting support have no evidence table and stay readable.
    pub fn reporting_binding(&self, task: &TaskId) -> Result<ReportingBinding> {
        self.step()?;
        let found = self
            .db
            .query_row(
                "SELECT l.operation, l.attempt, o.child, o.operation,
                        (SELECT f.status FROM task_facts f WHERE f.id=l.task AND f.valid=1)
                 FROM lifecycle_records l
                 LEFT JOIN ownership_records o
                   ON o.operation=l.operation AND o.attempt=l.attempt AND o.generation=l.generation
                 WHERE l.task=?1 AND l.generation=?2",
                params![task.as_str(), self.context.identity.generation],
                |row| {
                    Ok((
                        row.get::<_, Value>(0)?,
                        row.get::<_, Value>(1)?,
                        row.get::<_, Value>(2)?,
                        row.get::<_, Value>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional();
        let Some((operation, attempt, child, owned, status)) = found? else {
            return Ok(ReportingBinding::Absent);
        };
        let Some(status) = status else {
            return Ok(ReportingBinding::Absent);
        };
        let (Value::Text(operation), Value::Text(attempt)) = (operation, attempt) else {
            return Ok(ReportingBinding::Damaged);
        };
        if !matches!(owned, Value::Text(_)) || !valid_attempt(&attempt) {
            return Ok(ReportingBinding::Damaged);
        }
        let child = match child {
            Value::Null => return Ok(ReportingBinding::Absent),
            Value::Text(text) if text.len() <= 128 => {
                match crate::ownership_codec::decode_process(&text) {
                    Ok(child) => child,
                    Err(_) => return Ok(ReportingBinding::Damaged),
                }
            }
            _ => return Ok(ReportingBinding::Damaged),
        };
        // From here the binding exists: any evidence failure is "unreadable", not an error.
        let evidence = self
            .stored_evidence(task, &operation, &attempt)
            .unwrap_or_else(|_| Some(Vec::new()));
        Ok(ReportingBinding::Bound(ReportingContext {
            status,
            attempt,
            child,
            evidence,
        }))
    }

    /// `None` when nothing is stored; an empty vector when the stored row does not belong
    /// to the binding or cannot be read (the caller maps any error to it), which no archive
    /// decoder accepts.
    fn stored_evidence(
        &self,
        task: &TaskId,
        operation: &str,
        attempt: &str,
    ) -> Result<Option<Vec<u8>>> {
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
        let row = self
            .db
            .query_row(
                "SELECT operation, attempt, generation,
                        CASE WHEN typeof(payload)='blob' AND length(payload) BETWEEN 1 AND ?2
                             THEN payload END
                 FROM task_survivor_evidence WHERE task=?1",
                params![task.as_str(), MAX_PAYLOAD as i64],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<Vec<u8>>>(3)?,
                    ))
                },
            )
            .optional();
        match row {
            Ok(None) => Ok(None),
            Ok(Some((op, att, generation, Some(bytes))))
                if op == operation
                    && att == attempt
                    && generation == self.context.identity.generation =>
            {
                self.context.check_bounds(1, bytes.len())?;
                Ok(Some(bytes))
            }
            Ok(Some(_)) => Ok(Some(Vec::new())),
            Err(rusqlite::Error::SqliteFailure(..) | rusqlite::Error::InvalidColumnType(..)) => {
                Ok(Some(Vec::new()))
            }
            Err(error) => Err(error.into()),
        }
    }
}

fn valid_attempt(attempt: &str) -> bool {
    attempt.len() == 32
        && attempt
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
