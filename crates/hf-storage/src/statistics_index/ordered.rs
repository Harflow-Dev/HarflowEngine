use super::{
    STATISTICS_INDEX_MAX_BYTES, StatisticsIndexPublish, StatisticsSourceStamp, ordered_schema,
    ordered_source_stamp, source_stamp,
};
use crate::{Error, Result, Sha256Digest, Store, write_tx::Publish};
use hf_application::owner_runtime::DigestPort;
use hf_domain::task_read::TaskId;
use std::time::Instant;
#[derive(Clone, Debug, PartialEq)]
pub struct StatisticsIndexRow {
    pub task: TaskId,
    pub started_at: f64,
    pub payload: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct StatisticsIndexKey {
    pub started_at: f64,
    pub task: TaskId,
}
#[derive(Clone, Debug, PartialEq)]
pub struct StatisticsIndexPage {
    pub rows: Vec<StatisticsIndexRow>,
    pub has_more: bool,
}
pub(super) fn normalized(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}
pub(super) fn digest(stamp: &StatisticsSourceStamp, parts: &[&[u8]]) -> String {
    let binding = stamp.digest(b"harflow.statistics.ordered.v2");
    let mut framed = vec![binding.as_bytes()];
    let lengths: Vec<_> = parts
        .iter()
        .map(|p| (p.len() as u64).to_be_bytes())
        .collect();
    for (part, length) in parts.iter().zip(&lengths) {
        framed.push(length);
        framed.push(part);
    }
    Sha256Digest.digest_parts(&framed).as_str().to_owned()
}
pub(super) fn row_digest(stamp: &StatisticsSourceStamp, row: &StatisticsIndexRow) -> String {
    digest(
        stamp,
        &[
            b"row",
            &normalized(row.started_at).to_bits().to_be_bytes(),
            row.task.as_str().as_bytes(),
            &row.payload,
        ],
    )
}
pub(super) fn manifest_digest(
    stamp: &StatisticsSourceStamp,
    count: i64,
    bytes: i64,
    metadata: &[u8],
) -> String {
    digest(
        stamp,
        &[
            b"manifest",
            &count.to_be_bytes(),
            &bytes.to_be_bytes(),
            metadata,
        ],
    )
}
impl Store {
    /// Opt-in v2 publication. Up to 10,000 rows; max_rows bounds ordinary reads,
    /// not this complete set. Metadata (<=256 KiB) and row payloads share the
    /// configured max_bytes and hard 8 MiB budget. Each payload is <=256 KiB;
    /// empty opaque payloads are allowed. Empty row sets are valid.
    pub fn publish_statistics_rows(
        &self,
        stamp: &StatisticsSourceStamp,
        metadata: &[u8],
        rows: &[StatisticsIndexRow],
        deadline: Instant,
    ) -> Result<StatisticsIndexPublish> {
        self.publish_ordered_rows(stamp, metadata, rows, deadline, false)
    }

    /// Publish against the existing task-watch revision without installing triggers.
    pub fn publish_statistics_rows_from_watch(
        &self,
        stamp: &StatisticsSourceStamp,
        metadata: &[u8],
        rows: &[StatisticsIndexRow],
        deadline: Instant,
    ) -> Result<StatisticsIndexPublish> {
        self.publish_ordered_rows(stamp, metadata, rows, deadline, true)
    }

    fn publish_ordered_rows(
        &self,
        stamp: &StatisticsSourceStamp,
        metadata: &[u8],
        rows: &[StatisticsIndexRow],
        deadline: Instant,
        watch: bool,
    ) -> Result<StatisticsIndexPublish> {
        if stamp.watch != watch {
            return Err(Error::StatisticsIndexUnavailable);
        }
        let generation = &self.identity().generation;
        let physical = self.binding.physical_source()?;
        if stamp.generation != *generation || stamp.physical != physical {
            return Err(Error::StaleOwnership);
        }
        let bytes = validate(rows, metadata, self.limits.max_bytes)?;
        let metadata_digest = digest(stamp, &[b"metadata", metadata]);
        let manifest = manifest_digest(
            stamp,
            rows.len() as i64,
            bytes as i64,
            metadata_digest.as_bytes(),
        );
        let published = self.write_unless(deadline, Publish::Nothing, None, |tx| {
            let current = if watch { ordered_source_stamp(tx, generation, physical)? } else { source_stamp(tx, generation, physical)? };
            if current.as_ref() != Some(stamp) { return Ok(None); }
            if !ordered_schema::enabled(tx)? { ordered_schema::install(tx)?; }
            tx.execute("DELETE FROM main.statistics_ordered_rows", [])?;
            for row in rows {
                crate::connection::check_deadline(deadline)?;
                tx.execute("INSERT INTO main.statistics_ordered_rows VALUES(?1,?2,?3,?4)", (normalized(row.started_at), row.task.as_str(), &row.payload, row_digest(stamp, row)))?;
            }
            tx.execute("INSERT OR REPLACE INTO main.statistics_ordered_manifest VALUES(1,2,?1,?2,?3,?4,?5,?6,?7)", (&stamp.stored_epoch(), stamp.revision, rows.len() as i64, bytes as i64, &manifest, metadata, &metadata_digest))?;
            Ok(Some(()))
        })?;
        Ok(if published.is_some() {
            StatisticsIndexPublish::Published
        } else {
            StatisticsIndexPublish::Stale
        })
    }
}
fn validate(rows: &[StatisticsIndexRow], metadata: &[u8], bound: usize) -> Result<usize> {
    if rows.len() > 10_000 || metadata.len() > 256 * 1024 {
        return Err(Error::LimitExceeded);
    }
    let mut tasks = std::collections::BTreeSet::new();
    let mut bytes = metadata.len();
    for row in rows {
        if row.payload.len() > 256 * 1024 {
            return Err(Error::LimitExceeded);
        }
        if !row.started_at.is_finite() || !tasks.insert(&row.task) {
            return Err(Error::StatisticsIndexUnavailable);
        }
        bytes = bytes
            .checked_add(row.payload.len())
            .ok_or(Error::LimitExceeded)?;
        if bytes > bound.min(STATISTICS_INDEX_MAX_BYTES) {
            return Err(Error::LimitExceeded);
        }
    }
    if bytes > bound.min(STATISTICS_INDEX_MAX_BYTES) {
        return Err(Error::LimitExceeded);
    }
    Ok(bytes)
}
