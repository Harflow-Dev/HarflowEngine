#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The caller gate of `task-list-watch`: its order, its one session and its error mapping.
mod ctl_watch_support;
mod task_reads_support;

use ctl_watch_support::{Sessions, agent, baseline, run, unavailable, wait};

use hf_application::ctl::{
    state_inspect::RootClass,
    task_reads::{ReadError, StoreFailure, task_list_watch},
};
use hf_domain::{
    ctl::{
        caller::RefusalKind,
        inspect::{InspectReason, InspectStatus, StateInspection},
    },
    task_watch::WatchReason,
};
use std::time::{Duration, Instant};
use task_reads_support::{EMPTY_MARKER, FULL_MARKER, NONE_MARKERS, World, root};

#[test]
fn a_marker_refuses_before_the_root_and_the_store_whatever_its_value() {
    for markers in [FULL_MARKER, EMPTY_MARKER] {
        let world = World::new();
        let sessions = Sessions::new(&world);
        assert_eq!(
            run(&world, &sessions, markers, &wait(None)),
            Err(ReadError::Refused(RefusalKind::Agent))
        );
        assert!(world.order().is_empty(), "no port was touched");
        assert_eq!(sessions.opens.get(), 0);
    }
}

#[test]
fn usage_outranks_a_marker() {
    let world = World::new();
    let sessions = Sessions::new(&world);
    let mut request = wait(None);
    request.wait_seconds = 31;
    assert!(matches!(
        run(&world, &sessions, FULL_MARKER, &request),
        Err(ReadError::InvalidParams(_))
    ));
    assert!(world.order().is_empty());
}

#[test]
fn an_absent_or_empty_root_is_state_missing_and_opens_nothing() {
    for class in [RootClass::Absent, RootClass::Empty] {
        let mut world = World::new();
        world.class = class;
        let sessions = Sessions::new(&world);
        assert_eq!(
            run(&world, &sessions, NONE_MARKERS, &wait(Some("not a cursor"))),
            Ok(unavailable(WatchReason::StateMissing))
        );
        assert_eq!(world.order(), ["classify"]);
        assert_eq!(sessions.opens.get(), 0);
    }
}

#[test]
fn a_marker_outranks_a_missing_root() {
    let mut world = World::new();
    world.class = RootClass::Absent;
    let sessions = Sessions::new(&world);
    assert_eq!(
        run(&world, &sessions, FULL_MARKER, &wait(None)),
        Err(ReadError::Refused(RefusalKind::Agent))
    );
    assert_eq!(sessions.opens.get(), 0);
}

#[test]
fn a_refused_root_is_a_state_error_before_any_session() {
    let mut world = World::new();
    let inspection = StateInspection::new(
        &root(),
        InspectStatus::Incompatible,
        InspectReason::ForeignStore,
        Vec::new(),
    );
    world.class = RootClass::Refused(inspection.clone());
    let sessions = Sessions::new(&world);
    assert_eq!(
        run(&world, &sessions, NONE_MARKERS, &wait(None)),
        Err(ReadError::State(inspection))
    );
    assert_eq!(sessions.opens.get(), 0);
}

#[test]
fn an_admitted_caller_gates_then_watches_on_the_one_session_after_the_snapshot_closed() {
    let world = World::new();
    let sessions = Sessions::new(&world);
    let request = wait(Some("cursor"));
    assert_eq!(
        run(&world, &sessions, NONE_MARKERS, &request),
        Ok(baseline())
    );
    assert_eq!(
        world.order(),
        [
            "classify", "view", "open", "snapshot", "damaged", "related", "watch"
        ]
    );
    assert_eq!(sessions.opens.get(), 1);
    let watches = sessions.watches.borrow();
    assert_eq!(watches.len(), 1);
    let (session, live, seen, deadline) = &watches[0];
    assert_eq!(*sessions.snapshots.borrow(), [*session], "one session");
    assert_eq!(*live, 0, "the gate's read transaction had closed");
    assert_eq!(seen, &request);
    assert!(*deadline > Instant::now() + Duration::from_secs(5));
}

/// The contract owner's caller detection fails on any damaged task document, so damage
/// refuses (`Damaged`, which the ctl maps to `caller_undecidable` on a direct-only path) for a
/// direct caller and masks an agent ancestor alike; only an environment marker, which is read
/// first, still answers as an agent.
#[test]
fn damage_refuses_whoever_the_caller_is_and_never_watches() {
    for caller_kind in ["direct", "agent", "undecidable"] {
        let mut world = World::new();
        world.damaged = true;
        match caller_kind {
            "agent" => agent(&mut world),
            "undecidable" => world.view = Err(hf_application::ctl::task_reads::ViewFailure),
            _ => {}
        }
        let sessions = Sessions::new(&world);
        assert_eq!(
            run(&world, &sessions, NONE_MARKERS, &wait(None)),
            Err(ReadError::Damaged),
            "{caller_kind}"
        );
        assert_eq!(world.calls("watch"), 0, "{caller_kind}");
    }
}

#[test]
fn a_marker_still_answers_as_an_agent_over_damage() {
    let mut world = World::new();
    world.damaged = true;
    let sessions = Sessions::new(&world);
    assert_eq!(
        run(&world, &sessions, FULL_MARKER, &wait(None)),
        Err(ReadError::Refused(RefusalKind::Agent))
    );
    assert_eq!(world.calls("damaged"), 0);
}

#[test]
fn a_gate_snapshot_failure_ends_the_call_before_the_watch() {
    let world = World::new();
    let sessions = Sessions::new(&world);
    *sessions.snapshot_failure.borrow_mut() = Some(ReadError::Store(StoreFailure::Busy));
    assert_eq!(
        run(&world, &sessions, NONE_MARKERS, &wait(None)),
        Err(ReadError::Store(StoreFailure::Busy))
    );
    assert_eq!(world.calls("watch"), 0);
}

#[test]
fn the_gate_opens_the_root_it_classified() {
    let world = World::new();
    let sessions = Sessions::new(&world);
    run(&world, &sessions, NONE_MARKERS, &wait(None)).unwrap();
    let opened = sessions.opened.borrow();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].0, root());
}

/// The operation deadline bounds the open, the gate snapshot and the watch alike; the watch
/// gets it unchanged, and a sooner read deadline only tightens the open and the gate.
#[test]
fn the_operation_deadline_bounds_setup_gate_and_wait_and_is_not_recomputed() {
    let operation = Instant::now() + Duration::from_secs(9);
    for read in [
        Instant::now() + Duration::from_secs(600),
        Instant::now() + Duration::from_secs(2),
    ] {
        let world = World::new();
        let sessions = Sessions::new(&world);
        let mut reads = world.reads(NONE_MARKERS);
        reads.deadline = read;
        task_list_watch(&reads, &root(), &wait(None), operation, &sessions).unwrap();
        assert_eq!(world.view_deadlines.borrow()[0], read.min(operation));
        assert_eq!(sessions.opened.borrow()[0].1, read.min(operation));
        assert_eq!(sessions.snapshot_deadlines.borrow()[0], read.min(operation));
        assert_eq!(sessions.watches.borrow()[0].3, operation);
    }
}

/// Only a dataset coverage flag is incomplete, with no invalid fact: Python has no such flag, so
/// this pins the recorded difference. It refuses as `Damaged` (`caller_undecidable`).
#[test]
fn an_incomplete_coverage_flag_alone_refuses_like_damage() {
    // The scripted world reports root-wide damage through `damaged`, which is how the real
    // snapshot reports either a coverage flag or an invalid fact.
    let mut world = World::new();
    world.damaged = true;
    world.tasks.clear();
    let sessions = Sessions::new(&world);
    assert_eq!(
        run(&world, &sessions, NONE_MARKERS, &wait(None)),
        Err(ReadError::Damaged)
    );
    assert_eq!(world.calls("watch"), 0);
}
