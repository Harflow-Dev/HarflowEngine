#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod task_reads_support;

use hf_application::ctl::task_reads::{CursorArg, PageMode, PageRequest, list, page_with, status};
use hf_domain::ctl::{
    caller::{IdentityVerdict, PidObservation},
    task_projection::owner_capture,
    task_rows::ProcessRecord,
};
use task_reads_support::{NONE_MARKERS, RESPONDER, World, identity, record, root, task_id};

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
    assert_eq!(out.view.projection.status, "completed");
    assert!(!out.view.projection.active);
    assert_eq!(out.view.projection.identity_state, "dead");
    assert_eq!(out.view.supervision, None);
    assert_eq!(world.record_probes(), 0);
    assert_eq!(world.observed(RESPONDER), 1);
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
    assert_eq!(world.record_probes(), 2);
    assert_eq!(world.observed(RESPONDER), 1);
}

#[test]
fn dead_task_stays_running_while_its_verified_owner_can_settle_it() {
    let mut world = World::new();
    let mut task = record(8, "running", None, Some(408));
    task.owner = Some(ProcessRecord {
        pid: 409,
        start: Some(identity(409)),
    });
    world.tasks.push(task);
    world.seen.insert(408, PidObservation::Absent);
    world.seen.insert(409, observation(409, 1_409));

    let out = status(&world.reads(NONE_MARKERS), &root(), task_id(8).as_str()).unwrap();
    let projection = &out.view.projection;
    assert_eq!(projection.status, "running");
    assert!(projection.active);
    assert_eq!(projection.identity_state, "dead");
    assert!(!projection.needs_reconciliation);
    assert_eq!(projection.note, None);
    assert_eq!(
        out.view.supervision.as_ref().unwrap().owner,
        IdentityVerdict::Alive
    );
    assert_eq!(
        out.view.supervision.as_ref().unwrap().process,
        IdentityVerdict::Dead
    );
    assert_eq!(world.record_probes(), 2);
    assert_eq!(world.observed(RESPONDER), 1);
}

#[test]
fn dead_task_with_unverified_or_dead_owner_projects_unknown() {
    let cases = [
        (None, None, IdentityVerdict::Undecidable),
        (
            Some(ProcessRecord {
                pid: 411,
                start: Some(identity(411)),
            }),
            Some(PidObservation::Absent),
            IdentityVerdict::Dead,
        ),
        (
            Some(ProcessRecord {
                pid: 412,
                start: Some(identity(412)),
            }),
            Some(PidObservation::Unknown),
            IdentityVerdict::Undecidable,
        ),
    ];
    for (owner_record, owner_observation, expected_owner) in cases {
        let mut world = World::new();
        let mut task = record(9, "running", None, Some(410));
        task.owner = owner_record;
        world.tasks.push(task);
        world.seen.insert(410, PidObservation::Absent);
        if let Some(observation) = owner_observation {
            let pid = world.tasks[0].owner.as_ref().unwrap().pid;
            world.seen.insert(pid, observation);
        }

        let out = status(&world.reads(NONE_MARKERS), &root(), task_id(9).as_str()).unwrap();
        assert_eq!(out.view.projection.status, "unknown");
        assert!(!out.view.projection.active);
        assert!(out.view.projection.needs_reconciliation);
        let supervision = out.view.supervision.unwrap();
        assert_eq!(supervision.owner, expected_owner);
        assert_eq!(supervision.process, IdentityVerdict::Dead);
    }
}

#[test]
fn an_undecidable_task_remains_active_when_its_owner_is_alive() {
    let mut world = World::new();
    let mut task = record(10, "running", None, Some(413));
    task.owner = Some(ProcessRecord {
        pid: 414,
        start: Some(identity(414)),
    });
    world.tasks.push(task);
    world.seen.insert(413, PidObservation::Unknown);
    world.seen.insert(414, observation(414, 1_414));

    let out = status(&world.reads(NONE_MARKERS), &root(), task_id(10).as_str()).unwrap();
    assert_eq!(out.view.projection.status, "running");
    assert!(out.view.projection.active);
    assert_eq!(out.view.projection.identity_state, "uncertain");
    assert!(out.view.projection.needs_reconciliation);
    let supervision = out.view.supervision.unwrap();
    assert_eq!(supervision.owner, IdentityVerdict::Alive);
    assert_eq!(supervision.process, IdentityVerdict::Undecidable);
}

#[test]
fn a_live_owner_keeps_dead_task_in_active_page_and_counts() {
    let mut world = World::new();
    let mut task = record(11, "running", None, Some(415));
    task.owner = Some(ProcessRecord {
        pid: 416,
        start: Some(identity(416)),
    });
    world.tasks.push(task);
    world.seen.insert(415, PidObservation::Absent);
    world.seen.insert(416, observation(416, 1_416));

    let request = PageRequest {
        mode: PageMode::Plain,
        limit: 10,
        cursor: CursorArg::Absent,
        active_only: true,
        session: None,
    };
    let out = page_with(&world.reads(NONE_MARKERS), &root(), &request, &|_| 1).unwrap();

    assert_eq!(out.items.len(), 1);
    assert_eq!(out.items[0].projection.status, "running");
    assert_eq!(out.items[0].projection.identity_state, "dead");
    let counts = out.counts.unwrap();
    assert!(counts.complete);
    assert_eq!(counts.active, Some(1));
    assert_eq!(counts.active_root, Some(1));
    assert_eq!(world.record_probes(), 2);
    assert_eq!(world.observed(RESPONDER), 1);
}

#[test]
fn counts_do_not_probe_owner_when_the_task_process_is_alive_or_undecidable() {
    for (pid, child_seen) in [
        (417, observation(417, 1_417)),
        (418, PidObservation::Unknown),
    ] {
        let mut world = World::new();
        let mut task = record(12, "running", None, Some(pid));
        task.owner = Some(ProcessRecord {
            pid: pid + 1,
            start: Some(identity(pid + 1)),
        });
        world.tasks.push(task);
        world.seen.insert(pid, child_seen);
        world.seen.insert(pid + 1, observation(pid + 1, 1_418));

        let request = PageRequest {
            mode: PageMode::Plain,
            limit: 10,
            cursor: CursorArg::Absent,
            active_only: true,
            session: Some("absent-session".into()),
        };
        let out = page_with(&world.reads(NONE_MARKERS), &root(), &request, &|_| 1).unwrap();

        assert!(out.items.is_empty());
        assert_eq!(out.counts.unwrap().active_root, Some(1));
        assert_eq!(world.record_probes(), 1);
        assert_eq!(world.observed(RESPONDER), 1);
    }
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
    assert_eq!(world.record_probes(), 1);
    assert_eq!(world.observed(RESPONDER), 1);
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
    assert_eq!(world.record_probes(), 2);
    assert_eq!(world.observed(RESPONDER), 1);
}

#[test]
fn a_sessionless_live_task_counts_root_wide_and_matches_no_session() {
    let mut world = World::new();
    let mut task = record(13, "running", None, Some(419));
    task.facts.session_id = None;
    world.tasks.push(task);
    world.seen.insert(419, observation(419, 1_419));

    for (session, active) in [(None, 1), (Some("s".into()), 0)] {
        let request = PageRequest {
            mode: PageMode::Plain,
            limit: 10,
            cursor: CursorArg::Absent,
            active_only: true,
            session,
        };
        let out = page_with(&world.reads(NONE_MARKERS), &root(), &request, &|_| 1).unwrap();
        assert_eq!(out.items.len(), active);
        let counts = out.counts.unwrap();
        assert!(counts.complete);
        assert_eq!(counts.active, Some(active as u64));
        assert_eq!(counts.active_root, Some(1));
    }
}
