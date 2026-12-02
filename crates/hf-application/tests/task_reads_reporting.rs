#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The reporting binding as read by a full status and, behind the same guard, after a cancel.
mod task_reads_support;

use hf_application::ctl::{
    state_inspect::RootClass,
    task_reads::{ReadError, StoreFailure, reporting_binding, status, status_with},
};
use hf_domain::{
    ctl::caller::{PidObservation, RefusalKind},
    process::ProcessIdentity,
    survivor::{ReportingBinding, ReportingContext},
};
use task_reads_support::{
    EMPTY_MARKER, FULL_MARKER, NONE_MARKERS, World, caller,
    gate::{Path, run, world},
    identity, root, task_id,
};

fn context() -> ReportingContext {
    ReportingContext {
        status: "completed".into(),
        attempt: "0123456789abcdef0123456789abcdef".into(),
        child: identity(321),
        evidence: Some(vec![1, 2, 3]),
    }
}

fn scripted() -> World {
    let mut world = world();
    world.binding = Some(ReportingBinding::Bound(context()));
    world
}

fn binding_of(
    world: &World,
    markers: hf_domain::ctl::caller::EnvMarkers,
) -> Result<Option<ReportingBinding>, ReadError> {
    reporting_binding(&world.reads(markers), &root(), &task_id(1))
}

#[test]
fn full_status_serves_the_binding_read_in_its_own_snapshot() {
    let world = scripted();
    let out = status(&world.reads(NONE_MARKERS), &root(), task_id(1).as_str()).unwrap();
    assert_eq!(out.reporting, Some(ReportingBinding::Bound(context())));
    assert_eq!(world.bindings.borrow().len(), 1);
    assert_eq!(world.calls("snapshot"), 1);
}

#[test]
fn brief_status_does_not_read_the_binding() {
    let world = scripted();
    let out = status_with(
        &world.reads(NONE_MARKERS),
        &root(),
        task_id(1).as_str(),
        true,
    )
    .unwrap();
    assert_eq!(out.reporting, None);
    assert_eq!(world.bindings.borrow().len(), 0);
}

#[test]
fn damaged_and_absent_bindings_are_served_as_read() {
    for binding in [ReportingBinding::Damaged, ReportingBinding::Absent] {
        let mut world = world();
        world.binding = Some(binding.clone());
        let out = status(&world.reads(NONE_MARKERS), &root(), task_id(1).as_str()).unwrap();
        assert_eq!(out.reporting, Some(binding));
    }
    let out = status(&world().reads(NONE_MARKERS), &root(), task_id(1).as_str()).unwrap();
    assert_eq!(out.reporting, None);
}

#[test]
fn the_cancel_read_returns_the_binding_of_the_canonical_task() {
    let world = scripted();
    let found = binding_of(&world, NONE_MARKERS).unwrap();
    assert_eq!(found, Some(ReportingBinding::Bound(context())));
    assert_eq!(
        *world.bindings.borrow(),
        ["00000001-0000-4000-8000-000000000000"]
    );
    // Unlike status it resolves nothing, reads no record and takes one snapshot.
    assert_eq!(world.calls("snapshot"), 1);
    assert_eq!(world.calls("lookup"), 0);
}

#[test]
fn a_root_without_a_store_has_nothing_to_read_and_creates_nothing() {
    let mut world = scripted();
    world.class = RootClass::Absent;
    assert_eq!(binding_of(&world, NONE_MARKERS), Ok(None));
    assert_eq!(world.calls("snapshot"), 0);
    assert_eq!(world.bindings.borrow().len(), 0);
}

#[test]
fn the_cancel_read_applies_the_same_guard_as_status() {
    let live = |n: u32| {
        let mut world = scripted();
        world.callers = vec![caller(9, n)];
        world.seen.insert(n, PidObservation::Present(identity(n)));
        world
    };
    let blank = {
        let mut world = scripted();
        let mut row = caller(9, 400);
        row.process.start = None;
        world.callers = vec![row];
        world
    };
    let stale = |pid| {
        let mut world = scripted();
        world.callers = vec![caller(9, pid)];
        world.seen.insert(
            pid,
            PidObservation::Present(
                ProcessIdentity::new(pid, 1, 1, task_reads_support::BOOT.into()).unwrap(),
            ),
        );
        world
    };
    for (name, world) in [
        ("related agent alive", live(400)),
        ("undecidable related row", blank),
        ("related agent that is gone", stale(400)),
        ("no related rows", scripted()),
    ] {
        for markers in [NONE_MARKERS, EMPTY_MARKER, FULL_MARKER] {
            let expected = run(&world, markers, Path::Status);
            let found = binding_of(&world, markers).map(|_| ());
            assert_eq!(found, expected, "{name} {markers:?}");
        }
    }
    assert_eq!(
        binding_of(&live(400), NONE_MARKERS),
        Err(ReadError::Refused(RefusalKind::Agent))
    );
}

#[test]
fn a_refused_guard_never_reads_the_binding() {
    let mut world = scripted();
    world.callers = vec![caller(9, 400)];
    world
        .seen
        .insert(400, PidObservation::Present(identity(400)));
    assert!(binding_of(&world, NONE_MARKERS).is_err());
    assert_eq!(world.bindings.borrow().len(), 0);
    let marked = scripted();
    assert!(binding_of(&marked, FULL_MARKER).is_err());
    assert_eq!(marked.calls("snapshot"), 0);
    assert_eq!(marked.bindings.borrow().len(), 0);
}

#[test]
fn a_store_failure_is_an_error_and_a_failed_binding_read_is_none() {
    let mut failing = scripted();
    failing.open_error = Some(StoreFailure::Busy);
    assert_eq!(
        binding_of(&failing, NONE_MARKERS),
        Err(ReadError::Store(StoreFailure::Busy))
    );
    // A snapshot that cannot read the binding reports none: the caller omits the report.
    let bare = world();
    assert_eq!(binding_of(&bare, NONE_MARKERS), Ok(None));
    assert_eq!(bare.bindings.borrow().len(), 1);
}

#[test]
fn a_damaged_store_is_refused_like_a_status_read() {
    let mut world = scripted();
    world.damaged = true;
    let expected = run(&world, NONE_MARKERS, Path::Status);
    assert_eq!(binding_of(&world, NONE_MARKERS).map(|_| ()), expected);
}
