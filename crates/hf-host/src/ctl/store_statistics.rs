//! Optional ordered statistics reads; derivative failures leave the ordinary scan available.
use super::store_reads::failure;
use hf_application::ctl::task_reads::StoreFailure;
use hf_domain::{
    ctl::{
        statistics::{FINISHED_STATUSES, KNOWN_STATUSES, StatFacts, StatSource},
        statistics_time::{Bounds, micros_to_seconds},
    },
    task_read::TaskId,
};
use hf_interfaces::ctl::statistics_index::{STATISTICS_INDEX_FORMAT, decode_statistics_index_row};
use hf_storage::Error;
use hf_storage::StatisticsIndexKey;
use hf_storage::StatisticsIndexRow;
use hf_storage::StatisticsIndexView;
use hf_storage::TaskSnapshot;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

// Release measurements showed a gain for a single-page window and a loss for a
// full-corpus walk. Keep larger windows on the ordinary scan.
const INDEXED_WINDOW_ROWS: usize = 100;

pub(super) fn sources(
    snapshot: &TaskSnapshot<'_>,
    bounds: &Bounds,
    deadline: Instant,
) -> Result<Option<Vec<StatSource>>, StoreFailure> {
    match indexed(snapshot, bounds, deadline) {
        Ok(value) => Ok(value),
        Err(
            Error::StatisticsIndexUnavailable
            | Error::TaskWatchUnavailable
            | Error::LimitExceeded
            | Error::DeadlineExceeded,
        ) => Ok(None),
        Err(other) => Err(failure(&other)),
    }
}

fn check(deadline: Instant) -> Result<(), Error> {
    if Instant::now() >= deadline {
        Err(Error::DeadlineExceeded)
    } else {
        Ok(())
    }
}

struct Collected {
    facts: BTreeMap<TaskId, StatFacts>,
    bytes: usize,
}
impl Collected {
    fn add(&mut self, row: StatisticsIndexRow, deadline: Instant) -> Result<(), Error> {
        check(deadline)?;
        self.bytes = self
            .bytes
            .checked_add(row.payload.len())
            .ok_or(Error::LimitExceeded)?;
        if self.bytes > 8 * 1024 * 1024 || self.facts.len() >= 10_000 {
            return Err(Error::LimitExceeded);
        }
        let facts = decode_statistics_index_row(row.task, &row.payload)
            .ok_or(Error::StatisticsIndexUnavailable)?;
        if micros_to_seconds(facts.started_at_us) != row.started_at
            || !KNOWN_STATUSES.contains(&facts.status.as_str())
            || self.facts.contains_key(&facts.id)
        {
            return Err(Error::StatisticsIndexUnavailable);
        }
        self.facts.insert(facts.id.clone(), facts);
        check(deadline)
    }
}

fn indexed(
    snapshot: &TaskSnapshot<'_>,
    bounds: &Bounds,
    deadline: Instant,
) -> Result<Option<Vec<StatSource>>, Error> {
    check(deadline)?;
    let view = snapshot
        .statistics_index_view()?
        .ok_or(Error::StatisticsIndexUnavailable)?;
    check(deadline)?;
    let metadata = view.metadata()?;
    check(deadline)?;
    if metadata != STATISTICS_INDEX_FORMAT {
        return Err(Error::StatisticsIndexUnavailable);
    }
    let count = snapshot.statistics_window_count(bounds)?;
    if count > INDEXED_WINDOW_ROWS {
        return Ok(None);
    }
    let mut collected = Collected {
        facts: BTreeMap::new(),
        bytes: metadata.len(),
    };
    window(&view, bounds, deadline, &mut collected)?;
    if collected.facts.len() != count {
        return Err(Error::StatisticsIndexUnavailable);
    }
    let wanted = ancestry(&view, bounds, deadline, &mut collected)?;
    check(deadline)?;
    let mut sources = Vec::with_capacity(wanted.len());
    for (id, facts) in collected.facts {
        check(deadline)?;
        if wanted.contains(&id) {
            sources.push(StatSource::Task(Box::new(facts)));
        }
    }
    check(deadline)?;
    Ok(Some(sources))
}

fn window(
    view: &StatisticsIndexView<'_, '_>,
    bounds: &Bounds,
    deadline: Instant,
    collected: &mut Collected,
) -> Result<(), Error> {
    let mut after: Option<StatisticsIndexKey> = None;
    loop {
        check(deadline)?;
        let page = view.page(bounds.since, bounds.before, after.as_ref(), 100)?;
        check(deadline)?;
        if page.has_more && page.rows.is_empty() {
            return Err(Error::StatisticsIndexUnavailable);
        }
        for row in page.rows {
            if row.started_at < bounds.since
                || row.started_at >= bounds.before
                || after.as_ref().is_some_and(|key| {
                    row.started_at < key.started_at
                        || (row.started_at == key.started_at && row.task <= key.task)
                })
            {
                return Err(Error::StatisticsIndexUnavailable);
            }
            after = Some(StatisticsIndexKey {
                started_at: row.started_at,
                task: row.task.clone(),
            });
            collected.add(row, deadline)?;
        }
        if !page.has_more {
            return Ok(());
        }
    }
}

fn ancestry(
    view: &StatisticsIndexView<'_, '_>,
    bounds: &Bounds,
    deadline: Instant,
    collected: &mut Collected,
) -> Result<BTreeSet<TaskId>, Error> {
    let mut pending = BTreeSet::new();
    for facts in collected.facts.values() {
        check(deadline)?;
        let start = micros_to_seconds(facts.started_at_us);
        if FINISHED_STATUSES.contains(&facts.status.as_str())
            && bounds.since <= start
            && start < bounds.before
        {
            pending.insert(facts.id.clone());
        }
    }
    let mut wanted = BTreeSet::new();
    while !pending.is_empty() {
        check(deadline)?;
        let batch: Vec<_> = pending.iter().take(100).cloned().collect();
        let missing: Vec<_> = batch
            .iter()
            .filter(|id| !collected.facts.contains_key(*id))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let rows = view.lookup(&missing, deadline)?;
            check(deadline)?;
            if rows.len() != missing.len() {
                return Err(Error::StatisticsIndexUnavailable);
            }
            for (id, row) in missing.iter().zip(rows) {
                let row = row.ok_or(Error::StatisticsIndexUnavailable)?;
                if row.task != *id {
                    return Err(Error::StatisticsIndexUnavailable);
                }
                collected.add(row, deadline)?;
            }
        }
        for id in batch {
            check(deadline)?;
            pending.remove(&id);
            wanted.insert(id.clone());
            let facts = collected
                .facts
                .get(&id)
                .ok_or(Error::StatisticsIndexUnavailable)?;
            if let Some(parent) = &facts.continuation_of
                && !wanted.contains(parent)
            {
                pending.insert(parent.clone());
            }
        }
    }
    Ok(wanted)
}
