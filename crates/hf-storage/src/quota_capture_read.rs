//! Bounded point lookup of private committed capture evidence.
use super::{QuotaCaptureFact, validate_source};
use crate::{Error, Result, Store};
use hf_domain::{
    capture::FileIdentity,
    ownership::Digest,
    stream_observation::{DiagnosticSource, FailureDiagnostic, JsonText, ResetAt},
    task_lifecycle::LifecycleBinding,
};
use rusqlite::{Connection, OptionalExtension};
use std::time::Instant;
impl Store {
    pub fn read_private_quota_capture(
        &self,
        binding: &LifecycleBinding,
        deadline: Instant,
    ) -> Result<Option<QuotaCaptureFact>> {
        crate::ownership_write::generation(self, &binding.generation)?;
        let mut db = self.admit(deadline)?;
        let tx = db.transaction()?;
        let current =
            crate::lifecycle_read::load(self, &tx, binding)?.ok_or(Error::OwnershipConflict)?;
        let fact = load(&tx, binding)?;
        if let Some(fact) = &fact {
            validate_source(&tx, &current, fact)?;
            let end = if fact.stderr() {
                current.observation.stderr_end
            } else {
                current.observation.stdout_end
            };
            if fact.end > end || current.ownership.child.is_none() {
                return Err(Error::InvalidOwnership);
            }
        }
        self.binding.check()?;
        crate::connection::check_deadline(deadline)?;
        Ok(fact)
    }
}
fn load(db: &Connection, binding: &LifecycleBinding) -> Result<Option<QuotaCaptureFact>> {
    let valid: Option<bool> = db.query_row("SELECT
 typeof(operation)='text' AND length(CAST(operation AS BLOB))=32 AND typeof(attempt)='text' AND length(CAST(attempt AS BLOB))=32 AND typeof(generation)='text' AND length(CAST(generation AS BLOB))=32
 AND typeof(schema_version)='integer' AND schema_version=?2 AND typeof(category)='text' AND category='usage_limit'
 AND typeof(reason)='text' AND length(CAST(reason AS BLOB))<=128 AND typeof(source)='text' AND length(CAST(source AS BLOB))<=32
 AND ((reset_kind IS NULL AND reset_value IS NULL) OR (typeof(reset_kind)='text' AND length(CAST(reset_kind AS BLOB))<=6 AND typeof(reset_value)='text' AND length(CAST(reset_value AS BLOB))<=128))
 AND typeof(start)='integer' AND start>=0 AND typeof(end)='integer' AND end>start AND end<=67108864
 AND typeof(extent_digest)='text' AND length(CAST(extent_digest AS BLOB))=64 AND extent_digest NOT GLOB '*[^0-9a-f]*'
 AND typeof(source_binding)='text' AND length(CAST(source_binding AS BLOB))=64 AND source_binding NOT GLOB '*[^0-9a-f]*'
 AND typeof(stdout_device)='blob' AND length(stdout_device)=8 AND typeof(stdout_inode)='blob' AND length(stdout_inode)=8
 AND typeof(stderr_device)='blob' AND length(stderr_device)=8 AND typeof(stderr_inode)='blob' AND length(stderr_inode)=8
 FROM private_quota_captures WHERE task=?1", rusqlite::params![binding.task.as_str(), crate::SCHEMA_VERSION], |r|r.get(0)).optional()?;
    match valid {
        None => return Ok(None),
        Some(false) => return Err(Error::InvalidOwnership),
        Some(true) => {}
    }
    let row = db.query_row("SELECT operation,attempt,generation,reason,source,reset_kind,reset_value,start,end,extent_digest,stdout_device,stdout_inode,stderr_device,stderr_inode,source_binding FROM private_quota_captures WHERE task=?1", [binding.task.as_str()], decode)?;
    fact(row, binding).map(Some)
}
fn fact(row: Row, binding: &LifecycleBinding) -> Result<QuotaCaptureFact> {
    if row.0 != binding.operation.as_str()
        || row.1 != binding.attempt.as_str()
        || row.2 != binding.generation.as_str()
    {
        return Err(Error::StaleOwnership);
    }
    let source = match row.4.as_str() {
        "stderr" => DiagnosticSource::Stderr,
        "stream:error" => DiagnosticSource::Stream("stream:error"),
        "stream:turn.failed" => DiagnosticSource::Stream("stream:turn.failed"),
        "stream:rate_limit_event" => DiagnosticSource::Stream("stream:rate_limit_event"),
        _ => return Err(Error::InvalidOwnership),
    };
    if row.3 != hf_domain::usage_limit::USAGE_LIMIT_REASON {
        return Err(Error::InvalidOwnership);
    }
    let reset_at = match (row.5.as_deref(), row.6) {
        (None, None) => None,
        (Some("number"), Some(s)) => Some(ResetAt::Number(JsonText(s))),
        (Some("text"), Some(s)) => Some(ResetAt::Text(s)),
        _ => return Err(Error::InvalidOwnership),
    };
    let fact = QuotaCaptureFact {
        diagnostic: FailureDiagnostic {
            category: "usage_limit",
            reason: hf_domain::usage_limit::USAGE_LIMIT_REASON,
            source,
            reset_at,
        },
        start: row.7,
        end: row.8,
        digest: Digest::new(row.9).map_err(|_| Error::InvalidOwnership)?,
        stdout_source: FileIdentity {
            device: row.10,
            inode: row.11,
        },
        stderr_source: FileIdentity {
            device: row.12,
            inode: row.13,
        },
        source_binding: Digest::new(row.14).map_err(|_| Error::InvalidOwnership)?,
    };
    if !fact.valid() {
        return Err(Error::InvalidOwnership);
    }
    Ok(fact)
}
type Row = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    u64,
    u64,
    String,
    u64,
    u64,
    u64,
    u64,
    String,
);
fn decode(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let number = |i| -> rusqlite::Result<u64> {
        let bytes: Vec<u8> = r.get(i)?;
        let array = bytes
            .try_into()
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        Ok(u64::from_be_bytes(array))
    };
    let offset = |i: usize| -> rusqlite::Result<u64> {
        let value: i64 = r.get(i)?;
        u64::try_from(value).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                i,
                rusqlite::types::Type::Integer,
                Box::new(error),
            )
        })
    };
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        offset(7)?,
        offset(8)?,
        r.get(9)?,
        number(10)?,
        number(11)?,
        number(12)?,
        number(13)?,
        r.get(14)?,
    ))
}
