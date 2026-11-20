//! Task-addressed requests derive their complete lifecycle binding inside the write.
use crate::{Error, Result, Store, write_tx::Publish};
use hf_domain::{
    ctl::caller::TERMINAL_STATUSES, ownership::Id, task_lifecycle::*, task_read::TaskId,
};
use rusqlite::{Connection, OptionalExtension};
use std::time::Instant;
impl Store {
    pub fn request_task_cancel(
        &self,
        task: &TaskId,
        requested_at: &str,
        deadline: Instant,
    ) -> Result<CancelRequestOutcome> {
        let mut outcome = CancelRequestOutcome::UnknownTask;
        self.write_unless(deadline, Publish::Nothing, None, |tx| {
            let Some(binding) = binding(tx, task)? else {
                outcome = rowless(tx, task)?;
                return Ok(None);
            };
            let request = CancelRequest {
                binding,
                reason: "user_requested".into(),
                // Invalid insertion data stays invalid without allocating beyond its cap;
                // replay/terminal outcomes still precede insertion-field validation.
                requested_at: if requested_at.len() <= 128 {
                    requested_at.into()
                } else {
                    String::new()
                },
            };
            let (result, inserted) = crate::cancel_request::request_in(self, tx, &request)?;
            outcome = result;
            Ok(inserted.then_some(()))
        })?;
        Ok(outcome)
    }
}
fn binding(db: &Connection, task: &TaskId) -> Result<Option<LifecycleBinding>> {
    let row: Option<(Option<String>,Option<String>,Option<String>)> = db.query_row(
        "SELECT CASE WHEN typeof(operation)='text' AND length(CAST(operation AS BLOB))=32 THEN operation END,CASE WHEN typeof(attempt)='text' AND length(CAST(attempt AS BLOB))=32 THEN attempt END,CASE WHEN typeof(generation)='text' AND length(CAST(generation AS BLOB))=32 THEN generation END FROM lifecycle_records WHERE task=?1",
        [task.as_str()], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
    ).optional()?;
    let Some((operation, attempt, generation)) = row else {
        return Ok(None);
    };
    let id = |value: Option<String>| {
        Id::new(value.ok_or(Error::InvalidOwnership)?).map_err(|_| Error::InvalidOwnership)
    };
    Ok(Some(LifecycleBinding {
        task: task.clone(),
        operation: id(operation)?,
        attempt: id(attempt)?,
        generation: id(generation)?,
    }))
}
fn rowless(db: &Connection, task: &TaskId) -> Result<CancelRequestOutcome> {
    let status: Option<String> = db.query_row(
        "SELECT status FROM task_facts WHERE id=?1 AND valid=1 AND typeof(status)='text' AND length(CAST(status AS BLOB))<=64",
        [task.as_str()], |row|row.get(0),
    ).optional()?;
    Ok(match status {
        Some(status) if TERMINAL_STATUSES.contains(&status.as_str()) => {
            CancelRequestOutcome::AlreadyTerminal { status }
        }
        _ => CancelRequestOutcome::UnknownTask,
    })
}
