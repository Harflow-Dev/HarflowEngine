//! One authorized full-window statistics observation, without paging or cursor creation.
use super::{
    ReadError, Reads, StatsMeta, StatsOut, StatsSizing, TaskSnapshotPort,
    feed_ports::FeedPort,
    gate::{Entry, Family, Observer, authorize, check_damage, enter},
    statistics::{Built, EMPTY_GENERATION, build, limits_for},
};
use hf_domain::ctl::{
    caller::{GatePath, marker_refusal},
    state_root::StateRoot,
    statistics::{Diagnostic, Projection, StatItem, StatSource, generation_entries},
    statistics_time::Bounds,
};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum StatisticsObservation {
    Ready {
        meta: StatsMeta,
        items: Vec<StatItem>,
    },
    Unavailable(Vec<Diagnostic>),
    Preparing(Vec<Diagnostic>),
}

/// Observe all finished executions in the window in one bounded authorized snapshot.
pub fn statistics_observation(
    reads: &Reads<'_>,
    root: &StateRoot,
    bounds: Option<Bounds>,
    sizing: &dyn StatsSizing,
    duration: Duration,
) -> Result<StatisticsObservation, ReadError> {
    let limits = limits_for(reads, duration, None);
    let checked = || {
        bounds.ok_or_else(|| {
            ReadError::InvalidParams(
                "Statistics require ordered timezone-qualified bounds".to_string(),
            )
        })
    };
    within_snapshot(
        reads,
        root,
        || {
            checked()?;
            Ok(empty())
        },
        &mut |snapshot| {
            let bounds = checked()?;
            match build(snapshot, limits, &bounds, false, sizing)? {
                Built::Complete {
                    sources,
                    projection,
                } => {
                    let out = observed(snapshot, &sources, projection)?;
                    if matches!(&out, StatisticsObservation::Ready { meta, .. } if meta.generation != EMPTY_GENERATION)
                        && Instant::now() >= limits.statistics
                    {
                        return Ok(StatisticsObservation::Unavailable(vec![Diagnostic::new(
                            "discovery_budget",
                            "Statistics foreground deadline exhausted",
                        )]));
                    }
                    Ok(out)
                }
                Built::Other(StatsOut::Unavailable(d)) => Ok(StatisticsObservation::Unavailable(d)),
                Built::Other(StatsOut::Preparing(d)) => Ok(StatisticsObservation::Preparing(d)),
                Built::Other(StatsOut::Ready(_)) => Err(ReadError::Internal),
            }
        },
    )
}

fn empty() -> StatisticsObservation {
    StatisticsObservation::Ready {
        meta: StatsMeta {
            generation: EMPTY_GENERATION.to_string(),
            eligible: 0,
            diagnostics: Vec::new(),
        },
        items: Vec::new(),
    }
}

pub(super) fn observed(
    feeds: &dyn FeedPort,
    sources: &[StatSource],
    projection: Projection,
) -> Result<StatisticsObservation, ReadError> {
    if !projection.complete {
        return Ok(StatisticsObservation::Unavailable(projection.diagnostics));
    }
    if projection.relevant.is_empty() {
        return Ok(empty());
    }
    let entries = generation_entries(sources, &projection.relevant);
    let generation = feeds
        .statistics_generation(&entries)
        .map_err(ReadError::from)?;
    Ok(StatisticsObservation::Ready {
        meta: StatsMeta {
            generation,
            eligible: projection.items.len(),
            diagnostics: projection.diagnostics,
        },
        items: projection.items,
    })
}

/// Return the value only once the store has successfully completed its closing checks.
pub(super) fn within_snapshot<T>(
    reads: &Reads<'_>,
    root: &StateRoot,
    no_store: impl FnOnce() -> Result<T, ReadError>,
    read: &mut dyn FnMut(&dyn TaskSnapshotPort) -> Result<T, ReadError>,
) -> Result<T, ReadError> {
    if let Some(kind) = marker_refusal(GatePath::DirectOnly, reads.markers) {
        return Err(ReadError::Refused(kind));
    }
    let (marker, view) = match enter(reads, root, GatePath::DirectOnly)? {
        Entry::NoStore => return no_store(),
        Entry::Store { marker, view } => (marker, view),
    };
    let mut observer = Observer::new(reads.process, reads.deadline);
    let mut out = None;
    reads
        .store
        .with_snapshot(root, reads.deadline, &mut |snapshot| {
            check_damage(snapshot)?;
            authorize(
                GatePath::DirectOnly,
                snapshot,
                marker,
                &view,
                Family::Complete,
                &mut observer,
            )?;
            out = Some(read(snapshot)?);
            Ok(())
        })?;
    out.ok_or(ReadError::Internal)
}
