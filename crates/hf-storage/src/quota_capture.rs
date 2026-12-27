//! Private first-wins quota capture evidence, independent of terminal disclosure.
use crate::{Error, Result};
use hf_application::{
    quota_capture::{QuotaCaptureAdmission, QuotaCaptureFact, QuotaCaptureRequest, source_binding},
    task_lifecycle::{CaptureProgress, DurableCaptureRequest},
};
use hf_domain::{
    stream_observation::{DiagnosticSource, ResetAt},
    task_lifecycle::{ExecutionObservation, LifecycleEvidence},
};
use rusqlite::{Connection, OptionalExtension, params};
#[path = "quota_capture_read.rs"]
mod read;
pub(crate) fn schema() -> String {
    format!("CREATE TABLE private_quota_captures(
 task TEXT PRIMARY KEY NOT NULL REFERENCES lifecycle_records(task), operation TEXT NOT NULL,
 attempt TEXT NOT NULL, generation TEXT NOT NULL, schema_version INTEGER NOT NULL CHECK(schema_version={}),
 category TEXT NOT NULL CHECK(category='usage_limit'), reason TEXT NOT NULL,
 source TEXT NOT NULL CHECK(source IN('stderr','stream:error','stream:rate_limit_event','stream:turn.failed')),
 reset_kind TEXT, reset_value TEXT,
 start INTEGER NOT NULL CHECK(start>=0), end INTEGER NOT NULL CHECK(end>start AND end<=67108864),
 extent_digest TEXT NOT NULL CHECK(length(extent_digest)=64 AND extent_digest NOT GLOB '*[^0-9a-f]*'),
 stdout_device BLOB NOT NULL CHECK(length(stdout_device)=8), stdout_inode BLOB NOT NULL CHECK(length(stdout_inode)=8),
 stderr_device BLOB NOT NULL CHECK(length(stderr_device)=8), stderr_inode BLOB NOT NULL CHECK(length(stderr_inode)=8),
 source_binding TEXT NOT NULL CHECK(length(source_binding)=64 AND source_binding NOT GLOB '*[^0-9a-f]*')
);", crate::SCHEMA_VERSION)
}
pub(crate) fn progress(o: &ExecutionObservation) -> CaptureProgress {
    CaptureProgress {
        stdout_end: o.stdout_end,
        stderr_end: o.stderr_end,
        known_loss: o.capture_known_loss,
    }
}
pub(crate) fn validate_source(
    db: &Connection,
    evidence: &LifecycleEvidence,
    fact: &QuotaCaptureFact,
) -> Result<()> {
    if !fact.valid()
        || fact.source_binding
            != source_binding(
                &crate::Sha256Digest,
                &evidence.binding,
                &fact.stdout_source,
                &fact.stderr_source,
            )
    {
        return Err(Error::InvalidOwnership);
    }
    let stored: Option<Option<String>> = db.query_row("SELECT CASE WHEN typeof(source_digest)='text' AND length(CAST(source_digest AS BLOB))=64 THEN source_digest ELSE NULL END FROM lifecycle_acceptance WHERE task=?1", [evidence.binding.task.as_str()], |r| r.get(0)).optional()?;
    if stored
        .as_ref()
        .is_some_and(|s| s.as_deref() != Some(fact.source_binding.as_str()))
    {
        return Err(Error::InvalidOwnership);
    }
    Ok(())
}
pub(crate) fn insert(
    db: &Connection,
    current: &LifecycleEvidence,
    previous: &ExecutionObservation,
    admission: &dyn QuotaCaptureAdmission,
) -> Result<()> {
    let fact = admission.fact();
    validate_source(db, current, fact)?;
    let before = progress(previous);
    let next = progress(&current.observation);
    let (prior_end, next_end) = if fact.stderr() {
        (before.stderr_end, next.stderr_end)
    } else {
        (before.stdout_end, next.stdout_end)
    };
    if fact.end <= prior_end || fact.end > next_end {
        return Err(Error::InvalidOwnership);
    }
    admission
        .admit(&QuotaCaptureRequest {
            capture: DurableCaptureRequest {
                binding: &current.binding,
                child: current
                    .ownership
                    .child
                    .as_ref()
                    .ok_or(Error::InvalidOwnership)?,
                previous: before,
                next,
            },
            fact,
        })
        .map_err(|_| Error::InvalidOwnership)?;
    let (kind, reset) = match &fact.diagnostic.reset_at {
        None => (None, None),
        Some(ResetAt::Number(s)) => (Some("number"), Some(s.0.as_str())),
        Some(ResetAt::Text(s)) => (Some("text"), Some(s.as_str())),
    };
    let source = match fact.diagnostic.source {
        DiagnosticSource::Stderr => "stderr",
        DiagnosticSource::Stream(s) => s,
    };
    db.execute("INSERT INTO private_quota_captures VALUES(?1,?2,?3,?4,?18,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)", params![
        current.binding.task.as_str(), current.binding.operation.as_str(), current.binding.attempt.as_str(), current.binding.generation.as_str(),
        fact.diagnostic.category, fact.diagnostic.reason, source, kind, reset, fact.start as i64, fact.end as i64, fact.digest.as_str(),
        fact.stdout_source.device.to_be_bytes().as_slice(), fact.stdout_source.inode.to_be_bytes().as_slice(), fact.stderr_source.device.to_be_bytes().as_slice(), fact.stderr_source.inode.to_be_bytes().as_slice(), fact.source_binding.as_str(), crate::SCHEMA_VERSION
    ])?;
    Ok(())
}
