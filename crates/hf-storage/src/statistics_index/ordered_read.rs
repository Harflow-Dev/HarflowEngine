use super::ordered::{
    StatisticsIndexKey, StatisticsIndexPage, StatisticsIndexRow, digest, manifest_digest,
    normalized, row_digest,
};
use super::{StatisticsSourceStamp, ordered_schema};
use crate::{Error, Result, TaskSnapshot};
use hf_domain::task_read::TaskId;
use rusqlite::OptionalExtension;
use std::time::Instant;
struct Manifest {
    metadata_digest: Vec<u8>,
}
const ROW_PROJECTION: &str = "started_at,CASE WHEN typeof(task)='text' AND length(CAST(task AS BLOB)) BETWEEN 1 AND 64 THEN task END,CASE WHEN typeof(payload)='blob' THEN length(payload) END,CASE WHEN typeof(payload)='blob' AND length(payload)<=min(?1,262144) THEN payload END,CASE WHEN typeof(digest)='text' AND length(CAST(digest AS BLOB))=64 THEN digest END";
fn payload_length(raw: &rusqlite::Row<'_>) -> Result<usize> {
    let length: Option<i64> = raw.get(2)?;
    let length = usize::try_from(length.ok_or(Error::StatisticsIndexUnavailable)?)
        .map_err(|_| Error::StatisticsIndexUnavailable)?;
    if length > 256 * 1024 {
        return Err(Error::StatisticsIndexUnavailable);
    }
    Ok(length)
}
/// A validated ordered derivative borrowed from one read snapshot.
/// Source and manifest checks are shared; payload bounds and digests apply to every read.
pub struct StatisticsIndexView<'snapshot, 'session> {
    snapshot: &'snapshot TaskSnapshot<'session>,
    stamp: StatisticsSourceStamp,
    manifest: Manifest,
}
impl TaskSnapshot<'_> {
    /// Validate the source and ordered manifest once for repeated bounded reads.
    pub fn statistics_index_view(&self) -> Result<Option<StatisticsIndexView<'_, '_>>> {
        let Some(stamp) = selected_stamp(self)? else {
            return Ok(None);
        };
        let Some(manifest) = manifest(self, &stamp)? else {
            return Ok(None);
        };
        Ok(Some(StatisticsIndexView {
            snapshot: self,
            stamp,
            manifest,
        }))
    }

    /// Look up selected task IDs in input order, preserving duplicates.
    pub fn statistics_index_lookup(
        &self,
        tasks: &[TaskId],
        deadline: Instant,
    ) -> Result<Option<Vec<Option<StatisticsIndexRow>>>> {
        if tasks.len() > 100 || tasks.len() > self.context.limits.max_rows {
            return Err(Error::InvalidTaskQuery);
        }
        crate::connection::check_deadline(deadline)?;
        let Some(stamp) = selected_stamp(self)? else {
            crate::connection::check_deadline(deadline)?;
            return Ok(None);
        };
        crate::connection::check_deadline(deadline)?;
        let manifest = manifest(self, &stamp)?;
        crate::connection::check_deadline(deadline)?;
        let Some(manifest) = manifest else {
            return Ok(None);
        };
        StatisticsIndexView {
            snapshot: self,
            stamp,
            manifest,
        }
        .lookup(tasks, deadline)
        .map(Some)
    }

    /// Read bounded diagnostic metadata independently of a page payload budget.
    pub fn statistics_index_metadata(&self) -> Result<Option<Vec<u8>>> {
        self.statistics_index_view()?
            .map(|view| view.metadata())
            .transpose()
    }

    /// Read a finite-second half-open range with an exclusive tuple seek.
    pub fn statistics_index_page(
        &self,
        since: f64,
        before: f64,
        after: Option<&StatisticsIndexKey>,
        limit: usize,
    ) -> Result<Option<StatisticsIndexPage>> {
        validate_page(self, since, before, after, limit)?;
        self.statistics_index_view()?
            .map(|view| view.page(since, before, after, limit))
            .transpose()
    }
}
impl StatisticsIndexView<'_, '_> {
    /// Look up exact task IDs in input order, preserving duplicates and missing slots.
    pub fn lookup(
        &self,
        tasks: &[TaskId],
        deadline: Instant,
    ) -> Result<Vec<Option<StatisticsIndexRow>>> {
        let bound = self
            .snapshot
            .context
            .limits
            .max_bytes
            .min(super::STATISTICS_INDEX_MAX_BYTES);
        if tasks.len() > 100 || tasks.len() > self.snapshot.context.limits.max_rows {
            return Err(Error::InvalidTaskQuery);
        }
        crate::connection::check_deadline(deadline)?;
        // Exact task lookup uses the unique task key, and one prepared statement serves all probes.
        let sql =
            format!("SELECT {ROW_PROJECTION} FROM main.statistics_ordered_rows WHERE task=?2");
        let mut statement = self.snapshot.db.prepare(&sql)?;
        let mut result = Vec::with_capacity(tasks.len());
        let mut remaining = bound;
        for task in tasks {
            crate::connection::check_deadline(deadline)?;
            self.snapshot.step()?;
            let mut rows = statement.query(rusqlite::params![remaining as i64, task.as_str()])?;
            let Some(raw) = rows.next()? else {
                result.push(None);
                continue;
            };
            let length = payload_length(raw)?;
            if length > remaining {
                return Err(Error::LimitExceeded);
            }
            // Payload is only materialized after both the per-row and aggregate budget checks.
            let (row, expected) = decode(raw)?;
            if row.task != *task || row_digest(&self.stamp, &row) != expected {
                return Err(Error::StatisticsIndexUnavailable);
            }
            remaining -= length;
            result.push(Some(row));
        }
        self.snapshot.step()?;
        crate::connection::check_deadline(deadline)?;
        Ok(result)
    }
    /// Read diagnostic metadata independently of the page payload budget.
    pub fn metadata(&self) -> Result<Vec<u8>> {
        self.snapshot.step()?;
        let metadata: Option<Vec<u8>> = self.snapshot.db.query_row("SELECT CASE WHEN typeof(metadata)='blob' AND length(metadata)<=?1 THEN metadata END FROM main.statistics_ordered_manifest WHERE singleton=1", [self.snapshot.context.limits.max_bytes.min(256 * 1024) as i64], |r| r.get(0))?;
        let metadata = metadata.ok_or(Error::LimitExceeded)?;
        if digest(&self.stamp, &[b"metadata", &metadata]).as_bytes()
            != self.manifest.metadata_digest
        {
            return Err(Error::StatisticsIndexUnavailable);
        }
        Ok(metadata)
    }
    /// Read an ordered finite-second half-open range and exclusive tuple seek.
    /// Each returned row is digest checked. Manifest counts detect missing rows;
    /// external key changes outside the page are not audited. Digests detect
    /// accidental damage, not hostile database rewriting.
    pub fn page(
        &self,
        since: f64,
        before: f64,
        after: Option<&StatisticsIndexKey>,
        limit: usize,
    ) -> Result<StatisticsIndexPage> {
        validate_page(self.snapshot, since, before, after, limit)?;
        self.snapshot.step()?;
        let bound = self
            .snapshot
            .context
            .limits
            .max_bytes
            .min(super::STATISTICS_INDEX_MAX_BYTES);
        let selection = format!("SELECT {ROW_PROJECTION} FROM main.statistics_ordered_rows");
        let after = after.filter(|key| key.started_at >= since);
        let sql = if after.is_some() {
            format!(
                "{selection} WHERE (started_at,task)>(?5,?6) AND started_at<?3 ORDER BY started_at,task LIMIT ?4"
            )
        } else {
            format!(
                "{selection} WHERE started_at>=?2 AND started_at<?3 ORDER BY started_at,task LIMIT ?4"
            )
        };
        let mut statement = self.snapshot.db.prepare(&sql)?;
        let mut cursor = if let Some(key) = after {
            statement.query(rusqlite::params![
                bound as i64,
                since,
                before,
                (limit + 1) as i64,
                normalized(key.started_at),
                key.task.as_str()
            ])?
        } else {
            statement.query(rusqlite::params![
                bound as i64,
                since,
                before,
                (limit + 1) as i64
            ])?
        };
        collect(self.snapshot, &self.stamp, &mut cursor, limit, bound)
    }
}
fn validate_page(
    snapshot: &TaskSnapshot<'_>,
    since: f64,
    before: f64,
    after: Option<&StatisticsIndexKey>,
    limit: usize,
) -> Result<()> {
    if !since.is_finite()
        || !before.is_finite()
        || since >= before
        || limit == 0
        || limit > 100
        || limit > snapshot.context.limits.max_rows
        || after.is_some_and(|k| !k.started_at.is_finite())
    {
        return Err(Error::InvalidTaskQuery);
    }
    Ok(())
}

fn collect(
    snapshot: &TaskSnapshot<'_>,
    stamp: &StatisticsSourceStamp,
    cursor: &mut rusqlite::Rows<'_>,
    limit: usize,
    bound: usize,
) -> Result<StatisticsIndexPage> {
    let mut rows = Vec::new();
    let mut remaining = bound;
    let mut has_more = false;
    while let Some(raw) = cursor.next()? {
        snapshot.step()?;
        if rows.len() == limit {
            has_more = true;
            break;
        }
        let length = payload_length(raw)?;
        if length > remaining {
            if rows.is_empty() {
                return Err(Error::LimitExceeded);
            }
            has_more = true;
            break;
        }
        let (row, expected) = decode(raw)?;
        if row_digest(stamp, &row) != expected {
            return Err(Error::StatisticsIndexUnavailable);
        }
        remaining -= length;
        rows.push(row);
    }
    Ok(StatisticsIndexPage { rows, has_more })
}

fn selected_stamp(snapshot: &TaskSnapshot<'_>) -> Result<Option<StatisticsSourceStamp>> {
    snapshot.step()?;
    if !ordered_schema::enabled(snapshot.db)? {
        return Ok(None);
    }
    let epoch: Option<Option<Vec<u8>>> = snapshot.db.query_row(
        "SELECT CASE WHEN typeof(epoch)='text' AND length(CAST(epoch AS BLOB))<=38 THEN CAST(epoch AS BLOB) END FROM main.statistics_ordered_manifest WHERE singleton=1 AND version=2",
        [], |r| r.get(0),
    ).optional()?;
    match epoch {
        Some(Some(epoch)) if epoch.starts_with(b"watch:") => {
            snapshot.statistics_ordered_source_stamp()
        }
        Some(Some(_)) => snapshot.statistics_source_stamp(),
        Some(None) => Err(Error::StatisticsIndexUnavailable),
        None => Ok(None),
    }
}

fn manifest(
    snapshot: &TaskSnapshot<'_>,
    stamp: &StatisticsSourceStamp,
) -> Result<Option<Manifest>> {
    snapshot.step()?;
    let row = snapshot.db.query_row("SELECT CASE WHEN typeof(count)='integer' THEN count END, CASE WHEN typeof(bytes)='integer' THEN bytes END, CASE WHEN typeof(digest)='text' AND length(CAST(digest AS BLOB))=64 THEN CAST(digest AS BLOB) END, CASE WHEN typeof(metadata_digest)='text' AND length(CAST(metadata_digest AS BLOB))=64 THEN CAST(metadata_digest AS BLOB) END, CASE WHEN typeof(metadata)='blob' AND length(metadata)<=262144 THEN length(metadata) END FROM main.statistics_ordered_manifest WHERE singleton=1 AND version=2 AND epoch=?1 AND revision=?2", (&stamp.stored_epoch(),stamp.revision), |r| Ok((r.get::<_,Option<i64>>(0)?,r.get::<_,Option<i64>>(1)?,r.get::<_,Option<Vec<u8>>>(2)?,r.get::<_,Option<Vec<u8>>>(3)?,r.get::<_,Option<i64>>(4)?))).optional()?;
    let Some(row) = row else {
        return Ok(None);
    };
    let (Some(count), Some(bytes), Some(expected), Some(metadata_digest), Some(metadata_bytes)) =
        row
    else {
        return Err(Error::StatisticsIndexUnavailable);
    };
    let actual: i64 = snapshot.db.query_row(
        "SELECT count(*) FROM (SELECT task FROM main.statistics_ordered_rows LIMIT 10001)",
        [],
        |r| r.get(0),
    )?;
    if !(0..=10000).contains(&count)
        || !(0..=super::STATISTICS_INDEX_MAX_BYTES as i64).contains(&bytes)
        || !(0..=262144).contains(&metadata_bytes)
        || actual != count
        || metadata_bytes > bytes
        || manifest_digest(stamp, count, bytes, &metadata_digest).as_bytes() != expected
    {
        return Err(Error::StatisticsIndexUnavailable);
    }
    Ok(Some(Manifest { metadata_digest }))
}
fn decode(raw: &rusqlite::Row<'_>) -> Result<(StatisticsIndexRow, String)> {
    let invalid = |_| Error::StatisticsIndexUnavailable;
    let started_at: f64 = raw.get(0).map_err(invalid)?;
    if !started_at.is_finite() {
        return Err(Error::StatisticsIndexUnavailable);
    }
    let task: Option<String> = raw.get(1).map_err(invalid)?;
    let payload: Option<Vec<u8>> = raw.get(3)?;
    let digest: Option<String> = raw.get(4).map_err(invalid)?;
    let task = TaskId::new(task.ok_or(Error::StatisticsIndexUnavailable)?)
        .map_err(|_| Error::StatisticsIndexUnavailable)?;
    Ok((
        StatisticsIndexRow {
            started_at: normalized(started_at),
            task,
            payload: payload.ok_or(Error::StatisticsIndexUnavailable)?,
        },
        digest.ok_or(Error::StatisticsIndexUnavailable)?,
    ))
}
