//! Dedicated ordinary terminal admission for a successful result at unchanged raw EOF.
use crate::{Error, EventAppend, Result, TerminalPublication};
use hf_application::task_runtime::{EofResultAdmission, EofResultUsage};
use hf_domain::{process::ProcessExit, task_lifecycle::*};
use rusqlite::Transaction;

pub struct EofResultPublication<'a> {
    pub usage: &'a EventAppend,
    pub truncated: bool,
    pub admission: &'a dyn EofResultAdmission,
}
pub(crate) fn validate(
    tx: &Transaction<'_>,
    current: &LifecycleEvidence,
    p: &TerminalPublication<'_>,
    eof: &EofResultPublication<'_>,
) -> Result<()> {
    let old = &current.observation;
    let next = p.observation;
    crate::lifecycle_invariants::validate_observation(old, old)?;
    crate::lifecycle_invariants::validate_observation(old, next)?;
    let result = next.result.as_ref().ok_or(Error::InvalidOwnership)?;
    let usage = eof.usage;
    crate::event_writer::check_event(usage)?;
    if current.cancel.is_some()
        || old.result.is_some()
        || old.capture_known_loss
        || old.observation_gap
        || old.omitted_events != 0
        || old.drained
        || old.exit != ProcessExit::Unobserved
        || next.capture_known_loss
        || next.observation_gap
        || next.omitted_events != 0
        || next.stdout_end != old.stdout_end
        || next.stderr_end != old.stderr_end
        || !next.drained
        || !next.input_closed
        || next.exit != ProcessExit::Code(0)
        || !result.success
        || result.turn != current.binding.attempt
        || result.source_end != next.stdout_end
        || next.event_projection_truncated != (old.event_projection_truncated || eof.truncated)
        || usage.kind != "usage"
        || usage.raw_len != usage.body.len() as u64
        || usage.raw_len > 16384
        || usage.seq.checked_add(1) != Some(p.event.seq)
        || old
            .normalized_event_bytes
            .checked_add(usage.raw_len + 1)
            .is_none_or(|n| n > 64 * 1024 * 1024 - 131_072)
    {
        return Err(Error::InvalidOwnership);
    }
    let last = crate::event_writer::last_valid_seq(tx, &current.binding.task)?;
    if last.map_or(Some(1), |n| n.checked_add(1)) != Some(usage.seq) {
        return Err(Error::InvalidOwnership);
    }
    eof.admission
        .admit(
            current,
            next,
            EofResultUsage {
                kind: &usage.kind,
                seq: usage.seq,
                body: &usage.body,
                raw_len: usage.raw_len,
                truncated: eof.truncated,
            },
        )
        .map_err(|_| Error::InvalidOwnership)
}
