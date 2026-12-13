#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `DeadlineLiveness`: one observation per pid, and every verdict undecidable once the
//! request deadline has passed or an observation overran it.
use hf_application::ctl::{
    artifact_register::{DeadlineLiveness, Liveness},
    task_reads::{ProcessViewPort, ViewFailure},
};
use hf_domain::{
    ctl::{
        caller::{
            IdentityVerdict::{Alive, Dead, Undecidable},
            PidObservation, ProcessView,
        },
        task_rows::ProcessRecord,
    },
    process::ProcessIdentity,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    time::{Duration, Instant},
};

const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";

fn identity(pid: u32) -> ProcessIdentity {
    ProcessIdentity::new(pid, 1_000, 5, BOOT.to_string()).unwrap()
}

fn recorded(pid: u32) -> ProcessRecord {
    ProcessRecord {
        pid,
        start: Some(identity(pid)),
    }
}

#[derive(Default)]
struct Table {
    seen: HashMap<u32, PidObservation>,
    calls: RefCell<Vec<u32>>,
    sleep: Cell<Duration>,
}
impl ProcessViewPort for Table {
    fn view(&self, _: Instant) -> Result<ProcessView, ViewFailure> {
        Err(ViewFailure)
    }
    fn observe(&self, pid: u32) -> PidObservation {
        self.calls.borrow_mut().push(pid);
        std::thread::sleep(self.sleep.get());
        self.seen
            .get(&pid)
            .cloned()
            .unwrap_or(PidObservation::Absent)
    }
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

#[test]
fn verdicts_follow_the_observation_of_the_recorded_identity() {
    let mut table = Table::default();
    table.seen.insert(10, PidObservation::Present(identity(10)));
    table.seen.insert(11, PidObservation::Present(identity(99)));
    table.seen.insert(13, PidObservation::Zombie);
    table.seen.insert(14, PidObservation::Unknown);
    let live = DeadlineLiveness::new(&table, soon());
    assert_eq!(live.verdict(&recorded(10)), Alive);
    assert_eq!(live.verdict(&recorded(11)), Dead);
    assert_eq!(live.verdict(&recorded(12)), Dead, "absent");
    assert_eq!(live.verdict(&recorded(13)), Undecidable);
    assert_eq!(live.verdict(&recorded(14)), Undecidable);
    assert_eq!(
        live.verdict(&ProcessRecord {
            pid: 10,
            start: None
        }),
        Undecidable
    );
}

#[test]
fn each_pid_is_observed_at_most_once_per_instance() {
    let mut table = Table::default();
    table.seen.insert(10, PidObservation::Present(identity(10)));
    let live = DeadlineLiveness::new(&table, soon());
    for _ in 0..3 {
        assert_eq!(live.verdict(&recorded(10)), Alive);
    }
    assert_eq!(live.verdict(&recorded(11)), Dead);
    assert_eq!(*table.calls.borrow(), [10, 11]);
    // A fresh instance observes again.
    let fresh = DeadlineLiveness::new(&table, soon());
    assert_eq!(fresh.verdict(&recorded(10)), Alive);
    assert_eq!(table.calls.borrow().len(), 3);
}

#[test]
fn a_passed_deadline_makes_every_verdict_undecidable_without_observing() {
    let mut table = Table::default();
    table.seen.insert(10, PidObservation::Present(identity(10)));
    let live = DeadlineLiveness::new(&table, Instant::now());
    assert_eq!(live.verdict(&recorded(10)), Undecidable);
    assert!(table.calls.borrow().is_empty());
}

#[test]
fn an_observation_that_overran_the_deadline_is_undecidable_and_stays_so() {
    let mut table = Table::default();
    table.seen.insert(10, PidObservation::Present(identity(10)));
    table.sleep.set(Duration::from_millis(80));
    let live = DeadlineLiveness::new(&table, Instant::now() + Duration::from_millis(40));
    assert_eq!(live.verdict(&recorded(10)), Undecidable);
    assert_eq!(
        live.verdict(&recorded(10)),
        Undecidable,
        "the cached answer is kept"
    );
    assert_eq!(table.calls.borrow().len(), 1);
}

#[test]
fn after_the_deadline_an_already_observed_pid_is_undecidable_and_the_port_is_not_called_again() {
    let mut table = Table::default();
    table.seen.insert(10, PidObservation::Present(identity(10)));
    let live = DeadlineLiveness::new(&table, Instant::now() + Duration::from_millis(150));
    assert_eq!(live.verdict(&recorded(10)), Alive);
    assert_eq!(*table.calls.borrow(), [10]);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        live.verdict(&recorded(10)),
        Undecidable,
        "the cache is not consulted past the deadline"
    );
    assert_eq!(live.verdict(&recorded(11)), Undecidable, "a new pid too");
    assert_eq!(*table.calls.borrow(), [10], "no further probe");
}
