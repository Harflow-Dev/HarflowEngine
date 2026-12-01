#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Full internal Statistics observations retain one snapshot and withhold incomplete results.
mod statistics_support;
mod task_reads_support;

use hf_application::ctl::task_reads::{
    ReadError, Reads, StatisticsObservation, StoreFailure, TaskSnapshotPort, TaskStorePort,
    statistics_observation,
};
use hf_domain::{
    ctl::{caller::RefusalKind, state_root::StateRoot, statistics_time::Bounds},
    task_read::TaskId,
};
use statistics_support::{SMALL, done, window, world};
use std::time::{Duration, Instant};
use task_reads_support::{FULL_MARKER, NONE_MARKERS, World, root};

fn observe(
    world: &World,
    markers: hf_domain::ctl::caller::EnvMarkers,
    bounds: Option<Bounds>,
) -> Result<StatisticsObservation, ReadError> {
    statistics_observation(
        &world.reads(markers),
        &root(),
        bounds,
        &SMALL,
        Duration::from_secs(60),
    )
}

struct CloseFailure<'a>(&'a World);

impl TaskStorePort for CloseFailure<'_> {
    fn with_snapshot(
        &self,
        _root: &StateRoot,
        _deadline: Instant,
        action: &mut dyn FnMut(&dyn TaskSnapshotPort) -> Result<(), ReadError>,
    ) -> Result<(), ReadError> {
        self.0.note("snapshot".into());
        action(self.0)?;
        Err(ReadError::Store(StoreFailure::Busy))
    }
}

#[test]
fn full_projection_above_page_size_uses_one_snapshot_and_one_generation() {
    let fixture = world((0..125).map(|n| done(&format!("t{n:03}"), n)).collect());
    let result = observe(&fixture, NONE_MARKERS, Some(window())).unwrap();
    let StatisticsObservation::Ready { meta, items } = result else {
        panic!("expected the complete observation, got {result:?}");
    };

    assert_eq!(meta.eligible, 125);
    assert_eq!(items.len(), 125);
    assert_eq!(fixture.calls("snapshot"), 1);
    assert_eq!(fixture.calls("statistics_generation"), 1);
    assert_eq!(fixture.feed.entries.borrow()[0].len(), 125);
}

#[test]
fn a_managed_marker_refuses_before_any_statistics_source_read() {
    let fixture = world(vec![done("task", 0)]);
    assert_eq!(
        observe(&fixture, FULL_MARKER, Some(window())).unwrap_err(),
        ReadError::Refused(RefusalKind::Agent)
    );
    assert_eq!(fixture.calls("classify"), 0);
    assert_eq!(fixture.calls("snapshot"), 0);
    assert_eq!(fixture.calls("statistics_batch"), 0);
    assert_eq!(fixture.calls("history_rows"), 0);
    assert_eq!(fixture.calls("valid_rows"), 0);
    assert_eq!(fixture.calls("statistics_generation"), 0);
}

#[test]
fn incomplete_ancestry_returns_no_partial_facts_or_generation() {
    let mut orphan = done("orphan", 0);
    orphan.continuation_of = Some(TaskId::new("missing-parent".to_string()).unwrap());
    let fixture = world(vec![orphan]);
    let result = observe(&fixture, NONE_MARKERS, Some(window())).unwrap();
    assert!(
        matches!(result, StatisticsObservation::Unavailable(_)),
        "incomplete source must not expose an item list: {result:?}"
    );
    assert_eq!(fixture.calls("statistics_generation"), 0);
}

#[test]
fn snapshot_close_failure_withholds_an_available_observation() {
    let fixture = world(vec![done("task", 0)]);
    let store = CloseFailure(&fixture);
    let reads = Reads {
        roots: &fixture,
        store: &store,
        process: &fixture,
        markers: NONE_MARKERS,
        deadline: Instant::now() + Duration::from_secs(60),
    };
    assert_eq!(
        statistics_observation(
            &reads,
            &root(),
            Some(window()),
            &SMALL,
            Duration::from_secs(60)
        ),
        Err(ReadError::Store(StoreFailure::Busy))
    );
    assert_eq!(fixture.calls("statistics_generation"), 1);
}
