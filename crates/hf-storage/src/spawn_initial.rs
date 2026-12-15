//! Atomic Spawn bridge-event append and observation accounting.
use crate::{Error, EventAppend, Result};
use hf_application::task_runtime::InitialUserMessage;
use hf_domain::{
    event_read::{CaptureState, LogFacts},
    task_lifecycle::{ExecutionObservation, LifecycleEvidence},
};
use rusqlite::Transaction;
use std::time::Instant;

pub(crate) fn append(
    tx: &Transaction<'_>,
    current: &mut LifecycleEvidence,
    initial: Option<InitialUserMessage>,
    deadline: Instant,
) -> Result<()> {
    let Some(initial) = initial else {
        return Ok(());
    };
    if current.observation != ExecutionObservation::default()
        || crate::event_read::stream_optional(tx, &current.binding.task)?.is_some()
        || initial.body.is_empty()
        || initial.body.len() > crate::event_writer::EVENT_BODY_LIMIT
        || std::str::from_utf8(&initial.body).is_err()
    {
        return Err(Error::InvalidOwnership);
    }
    let event = EventAppend {
        seq: 1,
        kind: "user_message".into(),
        raw_len: initial.body.len() as u64,
        body: initial.body,
    };
    let facts = LogFacts {
        task_status: None,
        available: true,
        capture: CaptureState::Live,
        output_drained: None,
        eof_finished_seq: None,
        within_grace: false,
    };
    let stream = crate::event_writer::append_in(
        tx,
        &current.binding.task,
        std::slice::from_ref(&event),
        &facts,
        deadline,
    )?;
    current.observation.normalized_event_bytes = stream.complete_end;
    current.observation.event_projection_truncated = initial.truncated;
    Ok(())
}
