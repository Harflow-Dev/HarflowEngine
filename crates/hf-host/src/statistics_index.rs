//! Bounded refresh of the ordered Statistics derivative by an admitted maintenance writer.
use hf_application::ctl::task_reads::{
    STATISTICS_RAW_ENTRY_LIMIT, STATISTICS_SOURCE_LIMIT, ScanRow,
};
use hf_domain::ctl::{
    statistics::{KNOWN_STATUSES, StatFacts},
    statistics_time::micros_to_seconds,
};
use hf_interfaces::ctl::statistics_index::{
    STATISTICS_INDEX_FORMAT, encode_statistics_index_row, oversized_statistics_source,
};
use hf_storage::{
    Error, Limits, ReadSession, Result, STATISTICS_INDEX_MAX_BYTES, StatisticsIndexPublish,
    StatisticsIndexRow, StatisticsSourceStamp, Store, TaskSnapshot, WriterOptions,
};
use std::{collections::BTreeMap, path::Path, time::Instant};

const MAX_ANCESTORS: usize = 64;

/// Refresh an existing root. Unqualified history leaves the ordinary reader available.
/// Callers supply the deadline and are responsible for admitting maintenance on this root.
pub fn refresh(root: &Path, deadline: Instant) -> Result<Option<StatisticsIndexPublish>> {
    let leases = hf_platform::lease::shared();
    let read_limits = Limits {
        max_rows: 201,
        ..Limits::default()
    };
    let session = ReadSession::open(root, read_limits, deadline, leases.clone())?;
    let Some((stamp, rows)) = session.snapshot(deadline, |snapshot| build(snapshot, deadline))?
    else {
        return Ok(None);
    };
    drop(session);
    let write_limits = Limits {
        max_bytes: STATISTICS_INDEX_MAX_BYTES,
        ..Limits::default()
    };
    let options = WriterOptions::suppressed().with_flush(hf_platform::durability::port(
        hf_platform::durability::DEFAULT_DURABILITY,
    ));
    let writer = Store::open_with(root, write_limits, deadline, leases, options)?;
    writer
        .publish_statistics_rows_from_watch(&stamp, STATISTICS_INDEX_FORMAT, &rows, deadline)
        .map(Some)
}

fn build(
    snapshot: &TaskSnapshot<'_>,
    deadline: Instant,
) -> Result<Option<(StatisticsSourceStamp, Vec<StatisticsIndexRow>)>> {
    if snapshot.damaged()?
        || snapshot.history_rows(STATISTICS_RAW_ENTRY_LIMIT + 1)? > STATISTICS_RAW_ENTRY_LIMIT
    {
        return Ok(None);
    }
    let expected = snapshot.valid_rows(STATISTICS_SOURCE_LIMIT + 1)?;
    if expected > STATISTICS_SOURCE_LIMIT {
        return Ok(None);
    }
    let Some(stamp) = snapshot.statistics_ordered_source_stamp()? else {
        return Ok(None);
    };
    let Some((facts, rows)) = collect(snapshot, expected, deadline)? else {
        return Ok(None);
    };
    if !bounded_ancestry(&facts, deadline)? {
        return Ok(None);
    }
    Ok(Some((stamp, rows)))
}

fn collect(
    snapshot: &TaskSnapshot<'_>,
    expected: usize,
    deadline: Instant,
) -> Result<Option<(Vec<StatFacts>, Vec<StatisticsIndexRow>)>> {
    let mut sources = Vec::with_capacity(expected);
    let mut rows = Vec::with_capacity(expected);
    let mut bytes = STATISTICS_INDEX_FORMAT.len();
    let mut after: Option<String> = None;
    loop {
        let batch = snapshot.statistics_batch(after.as_deref(), deadline)?;
        if batch.expired || Instant::now() >= deadline {
            return Err(Error::DeadlineExceeded);
        }
        if batch.rows.is_empty() {
            return Ok((rows.len() == expected).then_some((sources, rows)));
        }
        for row in batch.rows {
            if Instant::now() >= deadline {
                return Err(Error::DeadlineExceeded);
            }
            let ScanRow::Facts(facts) = row else {
                return Ok(None);
            };
            if rows.len() >= expected
                || !KNOWN_STATUSES.contains(&facts.status.as_str())
                || oversized_statistics_source(&facts)
            {
                return Ok(None);
            }
            let Some(payload) = encode_statistics_index_row(&facts) else {
                return Ok(None);
            };
            bytes += payload.len();
            if bytes > STATISTICS_INDEX_MAX_BYTES || payload.len() > 256 * 1024 {
                return Ok(None);
            }
            after = Some(facts.id.as_str().to_owned());
            rows.push(StatisticsIndexRow {
                task: facts.id.clone(),
                started_at: micros_to_seconds(facts.started_at_us),
                payload,
            });
            sources.push(*facts);
        }
    }
}

/// The clean derivative admits only complete parent chains with bounded depth.
/// Cache depths instead of materializing the full set of ancestors for every task.
fn bounded_ancestry(facts: &[StatFacts], deadline: Instant) -> Result<bool> {
    let parents: BTreeMap<_, _> = facts
        .iter()
        .map(|facts| (&facts.id, facts.continuation_of.as_ref()))
        .collect();
    let mut depths = BTreeMap::new();
    for &id in parents.keys() {
        if Instant::now() >= deadline {
            return Err(Error::DeadlineExceeded);
        }
        let mut path = Vec::new();
        let mut next = Some(id);
        let mut depth = loop {
            let Some(task) = next else { break 0 };
            if let Some(cached) = depths.get(task) {
                break *cached;
            }
            if path.len() > MAX_ANCESTORS {
                return Ok(false);
            }
            let Some(parent) = parents.get(task) else {
                return Ok(false);
            };
            path.push(task);
            next = *parent;
        };
        if depth + path.len() > MAX_ANCESTORS + 1 {
            return Ok(false);
        }
        for task in path.into_iter().rev() {
            depth += 1;
            depths.insert(task, depth);
        }
    }
    Ok(true)
}
