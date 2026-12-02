//! The reporting read that follows a committed cancel request: it passes the same snapshot
//! guard as status, and a refusal, a failed snapshot or a replaced root omits the report
//! without failing the committed cancel. Runs in a fresh process under the cancellation owner
//! test runner.
use super::{
    cancel_subprocess::require_case,
    driver::Driver,
    harness::{Ctx, WriterConfig},
    serial_case,
    survivor_reads::Scripted,
};
use crate::task_runtime::{self, seams};
use hf_application::ctl::task_reads::Reads;
use hf_domain::{
    ctl::{
        caller::{EnvMarkers, PidObservation},
        state_root::StateRoot,
        task_rows::{CallerRow, ProcessRecord},
    },
    process::{ProcessExit, ProcessIdentity},
    survivor::{ReportingBinding, ReportingContext},
    task_lifecycle::CancelRequestOutcome,
    task_read::TaskId,
    task_runtime::CaptureLoss,
};
use hf_platform::task_runtime::caller::{CallerLink, CallerObservation, InitAnchor};
use std::{os::unix::fs::MetadataExt, rc::Rc, time::Instant};

const NAME: &str = "task_runtime::tests::survivor_control_cases::cancel_reporting_read_is_guarded_and_never_fails_the_committed_cancel";
const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;
const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";

fn synthetic_caller(uid: u32) -> CallerObservation {
    let identity = |pid, seconds| ProcessIdentity::new(pid, seconds, 1, BOOT.into()).unwrap();
    CallerObservation {
        chain: vec![
            CallerLink {
                identity: identity(800_001, 100),
                parent: 800_002,
                uid,
            },
            CallerLink {
                identity: identity(800_002, 99),
                parent: 1,
                uid,
            },
        ],
        init: InitAnchor {
            start_seconds: 1,
            start_microseconds: 1,
            boot_uuid: BOOT.into(),
            uid: 0,
        },
    }
}

fn binding() -> ReportingBinding {
    ReportingBinding::Bound(ReportingContext {
        status: "running".into(),
        attempt: "0123456789abcdef0123456789abcdef".into(),
        child: ProcessIdentity::new(4242, 1_700_000_000, 5, BOOT.into()).unwrap(),
        evidence: Some(vec![1, 2, 3]),
    })
}

fn reads(world: &Scripted) -> Reads<'_> {
    Reads {
        roots: world,
        store: world,
        process: world,
        markers: EnvMarkers::default(),
        deadline: Instant::now() + std::time::Duration::from_secs(600),
    }
}

fn live_agent_row() -> CallerRow {
    CallerRow {
        task: TaskId::new("11111111-1111-4111-8111-111111111111".into()).unwrap(),
        status: "running".into(),
        exit_code: None,
        process: ProcessRecord {
            pid: 400,
            start: Some(ProcessIdentity::new(400, 1_700_000_000, 5, BOOT.into()).unwrap()),
        },
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn cancel_reporting_read_is_guarded_and_never_fails_the_committed_cancel() {
    require_case(NAME);
    let _serial = serial_case();
    let ctx = Ctx::new("sv-control-reporting");
    let seed = ctx.seed("read", VERSION);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();
    let uid = std::fs::metadata(&ctx.dir).unwrap().uid();
    let caller = synthetic_caller(uid);
    let _caller = seams::install_caller(Rc::new(move |_, _| Ok(caller.clone())));
    let path = seed.root.clone();
    let root = StateRoot::from_normalized(path.to_string_lossy().into_owned());
    let task = seed.binding.task.as_str();

    // A failed snapshot: no reads at all. The cancel is still durable.
    let reply = task_runtime::cancel_task_with(&root, task, &|| None).unwrap();
    assert!(matches!(reply.outcome, CancelRequestOutcome::Requested(_)));
    assert_eq!(reply.reporting, None);

    // A guarded read of the canonical task returns the binding it found.
    let world = Scripted::new(Some(binding()));
    let reply = task_runtime::cancel_task_with(&root, task, &|| Some(reads(&world))).unwrap();
    assert!(matches!(
        reply.outcome,
        CancelRequestOutcome::AlreadyRequested(_)
    ));
    assert_eq!(reply.reporting, Some(binding()));
    assert_eq!(*world.asked.borrow(), [task.to_owned()]);

    // A snapshot without a binding is an omitted report, not a failure.
    let bare = Scripted::new(None);
    let reply = task_runtime::cancel_task_with(&root, task, &|| Some(reads(&bare))).unwrap();
    assert!(matches!(
        reply.outcome,
        CancelRequestOutcome::AlreadyRequested(_)
    ));
    assert_eq!(reply.reporting, None);
    assert_eq!(bare.asked.borrow().len(), 1);

    // The snapshot guard refuses while a related agent is alive: the binding is never read.
    let mut guarded = Scripted::new(Some(binding()));
    guarded.callers = vec![live_agent_row()];
    guarded.seen =
        PidObservation::Present(ProcessIdentity::new(400, 1_700_000_000, 5, BOOT.into()).unwrap());
    let reply = task_runtime::cancel_task_with(&root, task, &|| Some(reads(&guarded))).unwrap();
    assert!(matches!(
        reply.outcome,
        CancelRequestOutcome::AlreadyRequested(_)
    ));
    assert_eq!(reply.reporting, None);
    assert!(guarded.asked.borrow().is_empty());

    // A root replaced while the read runs omits the report; the cancel stays committed.
    let away = path.with_file_name("store-moved-away");
    let replaced = Scripted::new(Some(binding()));
    let moved = std::cell::Cell::new(false);
    let reply = task_runtime::cancel_task_with(&root, task, &|| {
        if !moved.replace(true) {
            std::fs::rename(&path, &away).unwrap();
        }
        Some(reads(&replaced))
    });
    if away.exists() {
        std::fs::rename(&away, &path).unwrap();
    }
    let reply = reply.unwrap();
    assert!(matches!(
        reply.outcome,
        CancelRequestOutcome::AlreadyRequested(_)
    ));
    assert_eq!(reply.reporting, None);

    assert!(
        driver
            .finish(ProcessExit::Code(0), CaptureLoss::None)
            .terminal
    );
    assert_eq!(driver.wait_finished(), ProcessExit::Code(0));
}
