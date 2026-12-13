#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The write transaction's second decision (`recheck`) and the ancestry walk behind both
//! decisions: a changed winner, rival, repository, status, process or chain refuses.
mod register_artifact_support;
use hf_application::ctl::artifact_register::{Admission, RegisterFailure, recheck, register};
use hf_domain::ctl::{
    caller::IdentityVerdict::{Dead, Undecidable},
    task_rows::ProcessRecord,
};
use register_artifact_support::{
    Live, OUTER, Port, Snap, WRAPPER, chain, failure, id, port, record, request, row, task,
};

const CHANGED: &str = "Caller identity changed";
const REQUALIFY: &str = "Caller task identity changed or is unavailable";

fn admitted() -> Admission {
    let port = port();
    register(&port, &request()).unwrap();
    let appended = port.appended.borrow();
    appended[0].2.clone()
}

fn again(snap: &Snap, live: &Live) -> Result<(), RegisterFailure> {
    recheck(snap, live, &Ok(chain()), &admitted())
}

/// Tasks `1..=count` where each continues the next; task 1 runs as the wrapper.
fn lineage(count: u32) -> Snap {
    let mut snap = Snap {
        rows: vec![row(1, WRAPPER)],
        ..Snap::default()
    };
    for n in 1..=count {
        let parent = (n < count).then_some(n + 1);
        snap = snap.with_record(record(n, if n == 1 { WRAPPER } else { 50 + n }, parent));
    }
    snap
}

fn registered_over(
    snap: Snap,
) -> Result<
    Vec<(
        hf_domain::task_read::TaskId,
        Option<hf_domain::task_read::TaskId>,
    )>,
    RegisterFailure,
> {
    let mut world = port();
    world.store = Some((snap, Live::alive()));
    register(&world, &request()).map(|_| world.appended.borrow()[0].2.expected.lineage.clone())
}

#[test]
fn an_unchanged_world_passes_the_second_decision() {
    assert_eq!(
        again(&register_artifact_support::standard_snap(), &Live::alive()),
        Ok(())
    );
}

#[test]
fn a_changed_chain_is_refused_whatever_the_store_says() {
    let admission = admitted();
    let snap = register_artifact_support::standard_snap();
    let mut shorter = chain();
    shorter.pop();
    let mut reborn = chain();
    reborn[1] = id(WRAPPER + 1);
    for now in [
        Ok(shorter),
        Ok(reborn),
        Ok(vec![]),
        Err(failure("Caller ancestry is unavailable")),
    ] {
        assert_eq!(
            recheck(&snap, &Live::alive(), &now, &admission),
            Err(failure(CHANGED))
        );
    }
}

#[test]
fn a_changed_winner_or_a_vanished_winner_is_refused() {
    // The wrapper's task ended and a task further up now matches.
    let live = Live::alive().with(WRAPPER, Dead);
    let mut other = register_artifact_support::standard_snap().with_record(record(3, OUTER, None));
    other.rows.push(row(3, OUTER));
    assert_eq!(again(&other, &live), Err(failure(CHANGED)));
    // Nobody is related any more.
    assert_eq!(
        again(&Snap::default(), &Live::alive()),
        Err(failure(CHANGED))
    );
    // A different task now runs as the nearest ancestor.
    let mut swapped = Snap {
        rows: vec![row(2, WRAPPER)],
        ..Snap::default()
    };
    swapped = swapped.with_record(record(2, WRAPPER, None));
    assert_eq!(again(&swapped, &Live::alive()), Err(failure(CHANGED)));
}

#[test]
fn a_new_ambiguous_or_unknown_candidate_is_refused() {
    let mut ambiguous =
        register_artifact_support::standard_snap().with_record(record(2, WRAPPER, None));
    ambiguous.rows.push(row(2, WRAPPER));
    assert_eq!(
        again(&ambiguous, &Live::alive()),
        Err(failure("Caller task identity is ambiguous or unverifiable"))
    );
    let mut unknown = register_artifact_support::standard_snap();
    unknown.rows.push(row(3, OUTER));
    assert_eq!(
        again(&unknown, &Live::alive().with(OUTER, Undecidable)),
        Err(failure("Caller identity is unavailable"))
    );
}

#[test]
fn a_changed_repository_status_lineage_or_process_is_refused() {
    let moved = |change: &dyn Fn(&mut hf_domain::ctl::task_rows::TaskRecord)| {
        let mut changed = record(1, WRAPPER, None);
        change(&mut changed);
        again(
            &Snap {
                rows: vec![row(1, WRAPPER)],
                ..Snap::default()
            }
            .with_record(changed),
            &Live::alive(),
        )
    };
    assert_eq!(
        moved(&|r| r.facts.repo_path = "/other".into()),
        Err(failure(CHANGED))
    );
    assert_eq!(
        moved(&|r| r.facts.status = "stopping".into()),
        Err(failure(CHANGED))
    );
    // Terminal with an exit code is no longer a caller at all.
    let requalified = Err(failure(REQUALIFY));
    assert_eq!(
        moved(&|r| {
            r.facts.status = "completed".into();
            r.facts.exit_code = Some(0);
        }),
        requalified
    );
    // PID reuse: the recorded process now carries another start.
    assert_eq!(
        moved(&|r| r.process = Some(ProcessRecord {
            pid: WRAPPER,
            start: Some(id(WRAPPER + 1))
        })),
        requalified
    );
    assert_eq!(moved(&|r| r.process = None), requalified);
}

#[test]
fn pid_reuse_between_the_decisions_is_refused() {
    let snap = register_artifact_support::standard_snap();
    // Observed dead: no match remains.
    assert_eq!(
        again(&snap, &Live::alive().with(WRAPPER, Dead)),
        Err(failure(CHANGED))
    );
    // Observed undecidable: the chain's process cannot be confirmed.
    assert_eq!(
        again(&snap, &Live::alive().with(WRAPPER, Undecidable)),
        Err(failure("Caller identity is unavailable"))
    );
    // The row now names another start of the same pid, alive.
    let mut reused = snap.clone();
    reused.rows[0].process = ProcessRecord {
        pid: WRAPPER,
        start: Some(id(WRAPPER + 1)),
    };
    assert_eq!(
        again(&reused, &Live::alive()),
        Err(failure("Caller identity is unavailable"))
    );
}

#[test]
fn the_write_refuses_when_the_second_decision_does() {
    let mut world = port();
    let mut later = register_artifact_support::standard_snap();
    later.rows.clear();
    world.admission = Some((later, Live::alive(), Ok(chain())));
    assert_eq!(register(&world, &request()), Err(failure(CHANGED)));
    assert!(world.appended.borrow().is_empty());
    // Unchanged, the same write goes through.
    let mut same = port();
    same.admission = Some((
        register_artifact_support::standard_snap(),
        Live::alive(),
        Ok(chain()),
    ));
    assert!(register(&same, &request()).is_ok());
    // The chain observed after waiting for the lock decides too.
    let mut moved = port();
    moved.admission = Some((
        register_artifact_support::standard_snap(),
        Live::alive(),
        Ok(vec![id(WRAPPER)]),
    ));
    assert_eq!(register(&moved, &request()), Err(failure(CHANGED)));
}

#[test]
fn a_resumed_task_is_accepted_with_its_whole_continuation_chain() {
    let walked = registered_over(lineage(3)).unwrap();
    assert_eq!(
        walked,
        [
            (task(1), Some(task(2))),
            (task(2), Some(task(3))),
            (task(3), None)
        ]
    );
    let single = registered_over(lineage(1)).unwrap();
    assert_eq!(single, [(task(1), None)]);
}

#[test]
fn the_walk_accepts_a_hundred_tasks_and_refuses_a_hundred_and_first() {
    assert_eq!(registered_over(lineage(100)).unwrap().len(), 100);
    assert_eq!(
        registered_over(lineage(101)),
        Err(failure("Task ancestry exceeds authority bounds"))
    );
}

#[test]
fn a_cycle_or_a_missing_parent_is_refused() {
    let looped = lineage(2).with_record(record(2, 52, Some(1)));
    assert_eq!(
        registered_over(looped),
        Err(failure("Task ancestry is cyclic"))
    );
    let itself = lineage(1).with_record(record(1, WRAPPER, Some(1)));
    assert_eq!(
        registered_over(itself),
        Err(failure("Task ancestry is cyclic"))
    );
    let gone = lineage(1).with_record(record(1, WRAPPER, Some(9)));
    assert_eq!(
        registered_over(gone),
        Err(failure("Task ancestry is unavailable"))
    );
}

#[test]
fn the_selected_record_is_requalified_before_the_walk() {
    let snap = || Snap {
        rows: vec![row(1, WRAPPER)],
        ..Snap::default()
    };
    let run = |snap: Snap, live: Live| {
        let mut world: Port = port();
        world.store = Some((snap, live));
        register(&world, &request()).map(|done| done.task)
    };
    assert_eq!(
        run(snap(), Live::alive()),
        Err(failure(REQUALIFY)),
        "no record"
    );
    let mut finishing = record(1, WRAPPER, None);
    finishing.facts.status = "completed".into();
    assert_eq!(
        run(snap().with_record(finishing.clone()), Live::alive()),
        Ok(task(1))
    );
    finishing.facts.exit_code = Some(0);
    assert_eq!(
        run(snap().with_record(finishing), Live::alive()),
        Err(failure(REQUALIFY))
    );
    let mut open = record(1, WRAPPER, None);
    open.process = Some(ProcessRecord {
        pid: WRAPPER,
        start: None,
    });
    assert_eq!(
        run(snap().with_record(open), Live::alive()),
        Err(failure(REQUALIFY))
    );
}
