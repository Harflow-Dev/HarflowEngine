//! Deterministic cuts in the owner startup path and its retained cause.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{
    ack_loss::{failure_of, is_unknown},
    burst_cases::raw_file,
    harness::{Act, Ctx, Outcome, Script, WriterConfig, drive_case, start_owner, with_case},
    observer::observe,
    probe::Probe,
    serial_case,
};
use crate::task_runtime::{
    owner_runtime::Runtime,
    seams::{self, OwnerPoint, WriterPoint},
    store_options,
};
use hf_application::durability::FlushPort;
use hf_domain::{
    ownership::Phase,
    process::ProcessIdentity,
    task_lifecycle::LifecycleEvidence,
    task_read::{AuthorizedScope, TaskQuery},
};
use hf_storage::{Limits, Store};
use std::{
    cell::RefCell,
    fs::File,
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cut {
    ClaimFlush,
    RawReady,
    BeforeSpawnCommit,
    AfterSpawnCommit,
}

#[derive(Debug, Default)]
struct Gate {
    reached: AtomicBool,
    released: AtomicBool,
    expired: AtomicBool,
}
impl Gate {
    fn wait(&self) {
        self.reached.store(true, Ordering::Release);
        let end = Instant::now() + Duration::from_secs(25);
        while !self.released.load(Ordering::Acquire) {
            if Instant::now() >= end {
                self.expired.store(true, Ordering::Release);
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
struct Release(Arc<Gate>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.released.store(true, Ordering::Release);
    }
}

#[derive(Debug)]
struct ClaimFlush {
    inner: Arc<dyn FlushPort>,
    calls: AtomicUsize,
    gate: Arc<Gate>,
}
impl FlushPort for ClaimFlush {
    fn flush(&self, file: &File) -> std::io::Result<()> {
        // The first flush settles the old watermark; the second follows the claim commit.
        if self.calls.fetch_add(1, Ordering::AcqRel) == 1 {
            self.gate.wait();
        }
        self.inner.flush(file)
    }
}

fn config(cut: Cut, gate: &Arc<Gate>) -> WriterConfig {
    let gate = gate.clone();
    if cut == Cut::ClaimFlush {
        return WriterConfig {
            options: Some(Arc::new(move |options| {
                let flush = Arc::new(ClaimFlush {
                    inner: options.flush.clone(),
                    calls: AtomicUsize::new(0),
                    gate: gate.clone(),
                });
                options.with_flush(flush)
            })),
            ..WriterConfig::default()
        };
    }
    WriterConfig {
        writer: Some(Arc::new(move |point, runtime| {
            let matched = match cut {
                Cut::RawReady => point == WriterPoint::BeforeAckSend && runtime.task.is_none(),
                Cut::BeforeSpawnCommit => {
                    point == WriterPoint::BeforeParentCheck && runtime.task.is_none()
                }
                Cut::AfterSpawnCommit => {
                    point == WriterPoint::BeforeAckSend && runtime.task.is_some()
                }
                Cut::ClaimFlush => false,
            };
            if matched {
                gate.wait();
            }
            false
        })),
        ..WriterConfig::default()
    }
}

type Snapshot = (
    Vec<u8>,
    u64,
    Phase,
    Option<ProcessIdentity>,
    Option<String>,
    Option<ProcessIdentity>,
);

fn read_after_claim_flush(probe: &Probe) -> (LifecycleEvidence, Option<String>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let store = loop {
        match Store::open_with(
            &probe.root,
            Limits::default(),
            deadline,
            hf_platform::lease::shared(),
            store_options::suppressed(),
        ) {
            Err(hf_storage::Error::Busy) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(2));
            }
            result => break result.unwrap(),
        }
    };
    let evidence = store
        .read_lifecycle(&probe.binding, deadline)
        .unwrap()
        .unwrap();
    let result = store
        .task_read(
            &AuthorizedScope::Global,
            &TaskQuery::StoredStatus(probe.binding.task.clone()),
            deadline,
        )
        .unwrap();
    let status = result
        .rows
        .first()
        .and_then(|row| row.status.clone())
        .map(|bytes| {
            let text = String::from_utf8(bytes).unwrap();
            let start = text.find("\"status\":\"").unwrap() + 10;
            text[start..start + text[start..].find('"').unwrap()].to_owned()
        });
    (evidence, status)
}

fn capture(cut: Cut, gate: Arc<Gate>, probe: &Probe, path: &Path, runtime: &Runtime) -> Snapshot {
    let mut release = Some(Release(gate));
    let cause = std::fs::read(path).unwrap();
    // The flush holds the storage I/O lock. Release it before opening a reader.
    if cut == Cut::ClaimFlush {
        drop(release.take());
    }
    let (evidence, task) = if cut == Cut::ClaimFlush {
        read_after_claim_flush(probe)
    } else {
        (probe.evidence(), probe.task_status())
    };
    let snapshot = (
        cause,
        evidence.revision,
        evidence.ownership.phase,
        evidence.ownership.child,
        task,
        runtime
            .agent
            .as_ref()
            .and_then(|child| child.registered_identity().cloned()),
    );
    drop(release);
    snapshot
}

fn assert_cut(cut: Cut, step: &str, snapshot: Snapshot) {
    let (cause, revision, phase, child, task, owned_agent) = snapshot;
    assert_eq!(cause, format!(
        "harflow-owner-retained-cause v2\nphase: start\nkind: poisoned\nerrno: -\nsource: -\nstartup_step: {step}\nend\n"
    ).as_bytes());
    let published = cut == Cut::AfterSpawnCommit;
    assert_eq!(
        phase,
        if published {
            Phase::SpawnObserved
        } else {
            Phase::Claimed
        }
    );
    assert_eq!(revision, if published { 2 } else { 1 });
    assert_eq!(child.is_some(), published);
    assert_eq!(
        task.as_deref(),
        if published { Some("running") } else { None }
    );
    assert_eq!(
        owned_agent.is_some(),
        matches!(cut, Cut::BeforeSpawnCommit | Cut::AfterSpawnCommit)
    );
    if published {
        assert_eq!(child, owned_agent);
    }
}

fn run_cut(cut: Cut, name: &str, step: &str) {
    let ctx = Ctx::new(name);
    let seed = ctx.seed(
        "read,init,text,result,eofwait,exit:0",
        hf_backends::backend_launch::CLAUDE_VERSION,
    );
    let gate = Arc::new(Gate::default());
    let script = Rc::new(Script::default()).on(
        OwnerPoint::AfterT1,
        Act::Pause(Box::new(move |runtime| {
            if matches!(cut, Cut::BeforeSpawnCommit | Cut::AfterSpawnCommit) {
                runtime.startup = Instant::now() + Duration::from_secs(8);
            }
        })),
    );
    let mut case = start_owner(&ctx, &seed, &config(cut, &gate), &script, None);
    if matches!(cut, Cut::ClaimFlush | Cut::RawReady) {
        case.runtime.startup = Instant::now() + Duration::from_secs(8);
    }
    let snapshot = Rc::new(RefCell::new(None));
    let saved = snapshot.clone();
    let probe = seed.probe.clone();
    let path = raw_file(&seed, "owner-retained.cause");
    let release = gate.clone();
    let (hook, findings) = observe(
        ctx.cleanup.clone(),
        Duration::from_secs(30),
        move |runtime| {
            *saved.borrow_mut() = Some(capture(cut, release.clone(), &probe, &path, runtime))
        },
        |_| Some(()),
    );
    let _retained = seams::install_owner_retained(hook);
    let (outcome, reply) = with_case(&ctx, case, |case| drive_case(&mut case.runtime));
    assert_eq!(outcome, Outcome::Retained);
    findings.take();
    assert!(gate.reached.load(Ordering::Acquire));
    assert!(!gate.expired.load(Ordering::Acquire));
    assert_cut(cut, step, snapshot.borrow_mut().take().unwrap());
    assert!(is_unknown(&failure_of(reply)));
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn ready_wait_after_claim_commit_records_writer_ready() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::startup_retained_cases::ready_wait_after_claim_commit_records_writer_ready",
    );
    let _serial = serial_case();
    run_cut(Cut::ClaimFlush, "cause-claim-flush", "writer_ready");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn raw_ready_wait_records_raw_ready() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::startup_retained_cases::raw_ready_wait_records_raw_ready",
    );
    let _serial = serial_case();
    run_cut(Cut::RawReady, "cause-raw-ready", "raw_ready");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn spawn_exchange_before_commit_records_publication() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::startup_retained_cases::spawn_exchange_before_commit_records_publication",
    );
    let _serial = serial_case();
    run_cut(
        Cut::BeforeSpawnCommit,
        "cause-spawn-before",
        "spawn_publication",
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn spawn_exchange_after_commit_records_publication() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::startup_retained_cases::spawn_exchange_after_commit_records_publication",
    );
    let _serial = serial_case();
    run_cut(
        Cut::AfterSpawnCommit,
        "cause-spawn-after",
        "spawn_publication",
    );
}
