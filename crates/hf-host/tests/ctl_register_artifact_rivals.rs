#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `register-artifact` next to a related task whose facts row is damaged, and the write
//! transaction's admission guard over storage with the real `recheck` and the same caller
//! scan the host adapter uses. The binary cannot be paused between its pre-write resolution
//! and its write, so the late changes (a task that finishes, a rival that appears, a process
//! that moves) are driven at the storage level with the application's own decision.
mod ctl_register_support;
use ctl_register_support::{
    OTHER, Ran, Scratch, TASK, deadline, facts, identity_of, items, register, seed_self, task_id,
};
use hf_application::ctl::{
    artifact_register::{
        Admission, Authority, CallerSnapshot, DeadlineLiveness, Hints, RegisterFailure, recheck,
    },
    task_reads::StoreFailure,
};
use hf_domain::{
    ctl::{
        history::{ArtifactItem, Observation},
        task_rows::{CallerRow, TaskRecord},
    },
    process::ProcessIdentity,
    task_read::TaskId,
};
use hf_platform::process::PsProcessView;
use hf_storage::{
    Error, ManifestLengths, ReadSession, Registered, Registrant, Store, TaskCreate, TaskProcess,
    TaskSnapshot,
};
use std::{cell::RefCell, process::Command};

const UNAVAILABLE: &str = "Caller identity is unavailable";
const CHANGED: &str = "Caller identity changed";
const AMBIGUOUS: &str = "Caller task identity is ambiguous or unverifiable";

fn failure(ran: &Ran) -> String {
    ran.stderr
        .trim_end()
        .strip_prefix("harflow-ctl: error: ")
        .unwrap_or(&ran.stderr)
        .to_owned()
}

/// A second running task on the given process.
fn add_task(store: &Store, scratch: &Scratch, id: &str, pid: u32) {
    let mut task_facts = facts(scratch, "running", None);
    task_facts.id = task_id(id);
    store
        .create_task(
            &TaskCreate {
                facts: task_facts,
                header: b"{}".to_vec(),
                status: b"{}".to_vec(),
                prompt: "p".into(),
                process: Some(TaskProcess {
                    pid,
                    start: Some(identity_of(pid)),
                }),
            },
            deadline(),
        )
        .unwrap();
}

fn sql(scratch: &Scratch, statement: &str) {
    let done = Command::new("/usr/bin/sqlite3")
        .arg(scratch.root().join("store.sqlite3"))
        .arg(statement)
        .output()
        .unwrap();
    assert!(done.status.success(), "{statement}: {done:?}");
}

fn damage(scratch: &Scratch, id: &str) {
    sql(
        scratch,
        &format!(
            "UPDATE task_facts SET valid=0, backend=NULL, repo_path=NULL, session_id=NULL, \
             status=NULL, exit_code=NULL, started_at=NULL, started_at_us=NULL, finished_at=NULL, \
             finished_at_us=NULL, output_drained=NULL, title=NULL, model=NULL, \
             continuation_of=NULL, chain_root=NULL WHERE id='{id}'"
        ),
    );
}

#[test]
fn a_damaged_related_task_next_to_the_valid_caller_makes_the_caller_unavailable() {
    let scratch = Scratch::new("damaged");
    let store = seed_self(&scratch);
    add_task(&store, &scratch, OTHER, std::process::id());
    damage(&scratch, OTHER);
    let plain = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!(
        (plain.code, failure(&plain).as_str()),
        (1, UNAVAILABLE),
        "{plain:?}"
    );
    // With a confirming marker the gate passes and the caller decision still refuses.
    let marked = register(&scratch, "out/a.txt", &[], &[("HARFLOW_TASK_ID", TASK)]);
    assert_eq!(
        (marked.code, failure(&marked).as_str()),
        (1, UNAVAILABLE),
        "{marked:?}"
    );
    assert!(items(&scratch).is_empty());
}

#[test]
fn the_same_rival_undamaged_is_ambiguous_and_a_repaired_store_registers_again() {
    let scratch = Scratch::new("rival");
    let store = seed_self(&scratch);
    add_task(&store, &scratch, OTHER, std::process::id());
    let ran = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!((ran.code, failure(&ran).as_str()), (1, AMBIGUOUS));
    // A rival that is finished is not a candidate: the caller registers.
    sql(
        &scratch,
        &format!(
            "UPDATE task_facts SET status='completed', exit_code=0, \
             finished_at='2026-01-10T10:05:00+00:00', finished_at_us=1768039500000000 \
             WHERE id='{OTHER}'"
        ),
    );
    let done = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!(done.code, 0, "{done:?}");
    assert_eq!(items(&scratch).len(), 1);
}

// The guard of the write transaction, as the host composes it.

struct Scan<'a, 'b>(&'a TaskSnapshot<'b>);
impl CallerSnapshot for Scan<'_, '_> {
    fn related(&self, ancestors: &[u32], limit: usize) -> Result<Vec<CallerRow>, StoreFailure> {
        self.0
            .related_callers_with_damaged(-1, ancestors, Some(limit))
            .map_err(|error| hf_storage::store_failure(&error))
    }
    fn record(&self, id: &TaskId) -> Result<Option<TaskRecord>, StoreFailure> {
        self.0
            .record(id)
            .map_err(|error| hf_storage::store_failure(&error))
    }
}

struct World {
    own: std::process::Child,
    chain: Vec<ProcessIdentity>,
    admission: Admission,
}
impl Drop for World {
    fn drop(&mut self) {
        let _ = self.own.kill();
        let _ = self.own.wait();
    }
}

/// The admission the pre-write resolution would have produced for task `TASK`, whose
/// process is this test process, called by a short-lived child of it.
fn world(scratch: &Scratch) -> World {
    let own = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let agent = identity_of(std::process::id());
    let chain = vec![identity_of(own.id()), agent.clone()];
    let admission = Admission {
        chain: chain.clone(),
        hints: Hints::default(),
        expected: Authority {
            task: task_id(TASK),
            process: agent,
            status: "running".into(),
            repo_path: scratch.repo(),
            lineage: vec![(task_id(TASK), None)],
        },
    };
    World {
        own,
        chain,
        admission,
    }
}

fn item(id: &str) -> ArtifactItem {
    ArtifactItem {
        artifact_id: id.into(),
        path: "/p/a".into(),
        kind: "report".into(),
        note: "n".into(),
        registered_at: "2026-01-10T10:04:00+00:00".into(),
        method: "verified_process_lineage".into(),
        registered: Observation {
            device: 1,
            inode: 2,
            size: 3,
            mtime_ns: 4,
        },
        plan: None,
    }
}

/// The guarded write; a guard refusal carries the reason the application gave.
#[allow(clippy::result_large_err)]
fn write(
    store: &Store,
    world: &World,
    id: &str,
) -> Result<Registered, (Error, Option<RegisterFailure>)> {
    let reason: RefCell<Option<RegisterFailure>> = RefCell::new(None);
    let system = PsProcessView::system();
    let guard = |snapshot: &TaskSnapshot<'_>| -> hf_storage::Result<()> {
        let live = DeadlineLiveness::new(&system, deadline());
        let now = Ok(world.chain.clone());
        match recheck(&Scan(snapshot), &live, &now, &world.admission) {
            Ok(()) => Ok(()),
            Err(failure) => {
                *reason.borrow_mut() = Some(failure);
                Err(Error::AdmissionRefused)
            }
        }
    };
    store
        .register_artifact(
            &task_id(TASK),
            &item(id),
            ManifestLengths {
                envelope: 164,
                item: 373,
            },
            Registrant::Caller,
            Some(&guard),
            deadline(),
        )
        .map_err(|error| (error, reason.take()))
}

fn state(scratch: &Scratch) -> (Option<(bool, String, usize)>, usize) {
    let session = ReadSession::open(
        scratch.root(),
        hf_storage::Limits::default(),
        deadline(),
        hf_platform::lease::shared(),
    )
    .unwrap();
    let head = session
        .snapshot(deadline(), |snapshot| {
            snapshot.artifact_manifest(&task_id(TASK))
        })
        .unwrap()
        .map(|head| (head.header_valid, head.revision, head.count));
    (head, items(scratch).len())
}

#[track_caller]
fn refused(scratch: &Scratch, store: &Store, world: &World, message: &str) {
    let before = state(scratch);
    let (error, reason) = write(store, world, "refused").unwrap_err();
    assert!(matches!(error, Error::AdmissionRefused), "{error:?}");
    assert_eq!(reason, Some(RegisterFailure::artifact(message)));
    assert_eq!(state(scratch), before, "nothing is committed");
}

#[test]
fn the_guard_admits_the_unchanged_caller_and_the_item_is_committed() {
    let scratch = Scratch::new("guard-ok");
    let store = seed_self(&scratch);
    let world = world(&scratch);
    assert_eq!(write(&store, &world, "first").unwrap(), Registered::Added);
    assert_eq!(state(&scratch).1, 1);
}

#[test]
fn a_damaged_rival_that_appears_before_the_write_refuses_inside_the_transaction() {
    let scratch = Scratch::new("guard-damaged");
    let store = seed_self(&scratch);
    let world = world(&scratch);
    add_task(&store, &scratch, OTHER, std::process::id());
    damage(&scratch, OTHER);
    refused(&scratch, &store, &world, UNAVAILABLE);
    // Once the damaged rival has no process row it is no longer related: the write goes on.
    sql(
        &scratch,
        &format!("DELETE FROM task_processes WHERE task='{OTHER}'"),
    );
    assert_eq!(write(&store, &world, "later").unwrap(), Registered::Added);
}

#[test]
fn a_valid_rival_that_appears_before_the_write_is_ambiguous() {
    let scratch = Scratch::new("guard-rival");
    let store = seed_self(&scratch);
    let world = world(&scratch);
    add_task(&store, &scratch, OTHER, std::process::id());
    refused(&scratch, &store, &world, AMBIGUOUS);
}

#[test]
fn a_caller_process_that_moved_or_a_changed_chain_is_a_changed_identity() {
    let scratch = Scratch::new("guard-moved");
    let store = seed_self(&scratch);
    let mut world = world(&scratch);
    // The chain observed again is not the admitted one.
    let kept = world.chain.clone();
    world.chain.pop();
    refused(&scratch, &store, &world, CHANGED);
    world.chain = kept;
    // The task's process row now names another process: no related task remains.
    sql(
        &scratch,
        &format!("UPDATE task_processes SET pid=99999 WHERE task='{TASK}'"),
    );
    refused(&scratch, &store, &world, CHANGED);
}

#[test]
fn a_task_that_finished_before_the_write_is_no_longer_running_and_the_guard_is_not_asked() {
    let scratch = Scratch::new("guard-finished");
    let store = seed_self(&scratch);
    let world = world(&scratch);
    sql(
        &scratch,
        &format!("UPDATE task_headers SET recorded_status='completed' WHERE id='{TASK}'"),
    );
    let before = state(&scratch);
    let (error, reason) = write(&store, &world, "late").unwrap_err();
    // The host reports this storage error as "Artifact owner is no longer running".
    assert!(matches!(error, Error::TaskFinished), "{error:?}");
    assert_eq!(reason, None);
    assert_eq!(state(&scratch), before);
}
