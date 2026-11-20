#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod task_reads_support;

use hf_application::ctl::task_reads::{list, status};
use hf_domain::ctl::{
    caller::{IdentityVerdict, PidObservation},
    task_projection::owner_capture,
    task_rows::ProcessRecord,
};
use task_reads_support::{NONE_MARKERS, World, identity, record, root, task_id};

fn observation(pid: u32, seconds: u64) -> PidObservation {
    PidObservation::Present(
        hf_domain::process::ProcessIdentity::new(
            pid,
            seconds,
            5,
            task_reads_support::BOOT.to_string(),
        )
        .unwrap(),
    )
}

#[test]
fn owner_and_agent_verdicts_are_served_independently() {
    let cases = [
        (observation(401, 1_401), IdentityVerdict::Alive, "live"),
        (
            PidObservation::Absent,
            IdentityVerdict::Dead,
            "lost_with_owner",
        ),
        (
            observation(401, 1_402),
            IdentityVerdict::Dead,
            "lost_with_owner",
        ),
        (
            PidObservation::Zombie,
            IdentityVerdict::Undecidable,
            "unknown",
        ),
        (
            PidObservation::Unknown,
            IdentityVerdict::Undecidable,
            "unknown",
        ),
    ];
    for (owner_seen, owner, capture) in cases {
        let mut world = World::new();
        let mut task = record(1, "running", None, Some(400));
        task.owner = Some(ProcessRecord {
            pid: 401,
            start: Some(identity(401)),
        });
        world.tasks.push(task);
        world.seen.insert(400, observation(400, 1_400));
        world.seen.insert(401, owner_seen);

        let out = status(&world.reads(NONE_MARKERS), &root(), task_id(1).as_str()).unwrap();
        let supervision = out.view.supervision.unwrap();
        assert_eq!(supervision.owner, owner);
        assert_eq!(supervision.process, IdentityVerdict::Alive);
        assert_eq!(owner_capture(owner).as_str(), capture);
        assert_eq!(out.view.projection.status, "running");
        assert_eq!(out.view.projection.identity_state, "alive");
    }
}

#[test]
fn terminal_records_skip_owner_observation_and_have_no_live_supervision() {
    let mut world = World::new();
    let mut task = record(2, "completed", Some(0), Some(402));
    task.owner = Some(ProcessRecord {
        pid: 403,
        start: Some(identity(403)),
    });
    world.tasks.push(task);

    let out = status(&world.reads(NONE_MARKERS), &root(), task_id(2).as_str()).unwrap();
    assert_eq!(out.view.supervision, None);
    assert_eq!(world.calls("observe"), 0);
}

#[test]
fn terminal_looking_status_without_exit_code_remains_unobserved() {
    let mut world = World::new();
    let mut task = record(7, "completed", None, Some(407));
    task.owner = Some(ProcessRecord {
        pid: 408,
        start: Some(identity(408)),
    });
    world.tasks.push(task);
    world.seen.insert(407, observation(407, 1_407));
    world.seen.insert(408, PidObservation::Absent);

    let out = status(&world.reads(NONE_MARKERS), &root(), task_id(7).as_str()).unwrap();
    assert_eq!(out.view.projection.status, "running");
    assert_eq!(out.view.projection.identity_state, "alive");
    let supervision = out.view.supervision.unwrap();
    assert_eq!(supervision.owner, IdentityVerdict::Dead);
    assert_eq!(supervision.process, IdentityVerdict::Alive);
    assert_eq!(world.calls("observe"), 2);
}

#[test]
fn missing_owner_evidence_is_undecidable_without_a_probe() {
    let mut world = World::new();
    world.tasks.push(record(6, "running", None, Some(406)));
    world.seen.insert(406, observation(406, 1_406));
    let out = status(&world.reads(NONE_MARKERS), &root(), task_id(6).as_str()).unwrap();
    let supervision = out.view.supervision.unwrap();
    assert_eq!(supervision.owner, IdentityVerdict::Undecidable);
    assert_eq!(supervision.process, IdentityVerdict::Alive);
    assert_eq!(world.calls("observe"), 1);
}

#[test]
fn one_list_caches_each_owner_and_agent_pid_observation() {
    let mut world = World::new();
    for n in 3..5 {
        let mut task = record(n, "running", None, Some(404));
        task.owner = Some(ProcessRecord {
            pid: 405,
            start: Some(identity(405)),
        });
        world.tasks.push(task);
    }
    world.seen.insert(404, observation(404, 1_404));
    world.seen.insert(405, PidObservation::Absent);

    let out = list(&world.reads(NONE_MARKERS), &root(), None).unwrap();
    assert_eq!(out.len(), 2);
    assert!(out.iter().all(|view| {
        view.supervision.as_ref().is_some_and(|supervision| {
            supervision.owner == IdentityVerdict::Dead
                && supervision.process == IdentityVerdict::Alive
        })
    }));
    assert_eq!(world.calls("observe"), 2);
}
