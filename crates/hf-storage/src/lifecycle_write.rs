//! Shared lifecycle evidence persistence inside the caller's admitted transaction.
use crate::{Error, Result, lifecycle_codec};
use hf_domain::task_lifecycle::LifecycleEvidence;
use rusqlite::{Transaction, params};

pub(crate) fn persist(tx: &Transaction<'_>, current: &mut LifecycleEvidence) -> Result<()> {
    current.revision = current
        .revision
        .checked_add(1)
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or(Error::LimitExceeded)?;
    let cancel = current.cancel.as_ref();
    tx.execute("UPDATE lifecycle_records SET revision=?2,cancel_seq=?3,cancel_reason=?4,cancel_at=?5,observation=?6 WHERE task=?1",params![current.binding.task.as_str(),current.revision as i64,cancel.map(|intent|intent.sequence as i64),cancel.map(|intent|intent.reason.as_str()),cancel.map(|intent|intent.accepted_at.as_str()),lifecycle_codec::encode(&current.observation)])?;
    if crate::task_writer::task_valid(tx, &current.binding.task)?.is_some() {
        crate::watch_meta::publish(tx)?;
    }
    Ok(())
}
