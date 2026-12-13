//! The ctl write retries only pre-effect Busy and keeps one absolute deadline.
use super::{
    cancel_subprocess::require_case,
    driver::Driver,
    harness::{Ctx, WriterConfig, deadline},
    serial_case,
};
use crate::task_runtime::{self, seams};
use hf_application::ctl::{
    task_control::ControlFailure,
    task_reads::{ReadError, StoreFailure},
};
use hf_domain::process::{ProcessExit, ProcessIdentity};
use hf_platform::task_runtime::caller::{CallerLink, CallerObservation, InitAnchor};
use std::{cell::RefCell, os::unix::fs::MetadataExt, rc::Rc, time::Instant};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;
const BOOT: &str = "abcdef01-2345-6789-abcd-ef0123456789";

pub(super) fn synthetic_caller(uid: u32) -> CallerObservation {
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

fn assert_single_unknown_and_deadline_attempt(
    root: &hf_domain::ctl::state_root::StateRoot,
    task: &str,
) {
    let stages = Rc::new(RefCell::new(Vec::new()));
    let observed = stages.clone();
    let _unknown = seams::install_control_write(Rc::new(move |stage, _, _| {
        observed.borrow_mut().push(stage);
        if stage == seams::ControlWriteStage::BeforeRequest {
            Err(hf_storage::Error::CommitOutcomeUnknown)
        } else {
            Ok(())
        }
    }));
    let error = task_runtime::cancel_task(root, task).unwrap_err();
    assert_eq!(
        error,
        ControlFailure::Unknown(
            "Cancel request commit outcome is unknown. Retrying cancel is safe.".into()
        )
    );
    assert_eq!(
        *stages.borrow(),
        [
            seams::ControlWriteStage::BeforeOpen,
            seams::ControlWriteStage::BeforeRequest,
        ]
    );
    drop(_unknown);

    stages.borrow_mut().clear();
    let observed = stages.clone();
    let _deadline = seams::install_control_write(Rc::new(move |stage, _, _| {
        observed.borrow_mut().push(stage);
        Err(hf_storage::Error::DeadlineExceeded)
    }));
    let error = task_runtime::cancel_task(root, task).unwrap_err();
    assert!(matches!(
        error,
        ControlFailure::Read(ReadError::Store(StoreFailure::Busy))
    ));
    assert_eq!(
        *stages.borrow(),
        [seams::ControlWriteStage::BeforeOpen],
        "deadline refusal must not retry"
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation subprocess runner"]
fn control_write_retries_busy_before_open_and_request_with_one_deadline() {
    require_case(
        "task_runtime::tests::control_busy::control_write_retries_busy_before_open_and_request_with_one_deadline",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("control-write-busy");
    let seed = ctx.seed("read", VERSION);
    let mut driver = Driver::start(&ctx, &seed, &WriterConfig::default());
    driver.spawn_child();

    let uid = std::fs::metadata(&ctx.dir).unwrap().uid();
    let caller = synthetic_caller(uid);
    let _caller = seams::install_caller(Rc::new(move |_, _| Ok(caller.clone())));

    let calls = Rc::new(RefCell::new(Vec::new()));
    let counts = Rc::new(RefCell::new([0usize; 2]));
    let observed = calls.clone();
    let attempts = counts.clone();
    let _write = seams::install_control_write(Rc::new(move |stage, task, deadline| {
        observed.borrow_mut().push((stage, task.clone(), deadline));
        let index = match stage {
            seams::ControlWriteStage::BeforeOpen => 0,
            seams::ControlWriteStage::BeforeRequest => 1,
        };
        let mut attempts = attempts.borrow_mut();
        let fail = attempts[index] == 0;
        attempts[index] += 1;
        if fail {
            Err(hf_storage::Error::Busy)
        } else {
            Ok(())
        }
    }));

    let root = hf_domain::ctl::state_root::StateRoot::from_normalized(
        seed.root.to_string_lossy().into_owned(),
    );
    assert_single_unknown_and_deadline_attempt(&root, seed.binding.task.as_str());
    let reply = task_runtime::cancel_task(&root, seed.binding.task.as_str()).unwrap();
    let request = match reply.outcome {
        hf_domain::task_lifecycle::CancelRequestOutcome::Requested(request) => request,
        other => panic!("expected first durable request, got {other:?}"),
    };
    let attempts = calls.borrow();
    assert_eq!(*counts.borrow(), [3, 2]);
    assert_eq!(attempts.len(), 5);
    let expected = [
        seams::ControlWriteStage::BeforeOpen,
        seams::ControlWriteStage::BeforeOpen,
        seams::ControlWriteStage::BeforeRequest,
        seams::ControlWriteStage::BeforeOpen,
        seams::ControlWriteStage::BeforeRequest,
    ];
    assert_eq!(
        attempts.iter().map(|call| call.0).collect::<Vec<_>>(),
        expected
    );
    assert!(attempts.iter().all(|call| call.1 == seed.binding.task));
    let absolute_deadline = attempts[0].2;
    assert!(absolute_deadline > Instant::now());
    assert!(attempts.iter().all(|call| call.2 == absolute_deadline));
    drop(attempts);

    let replay = seed.store().request_cancel(&request, deadline()).unwrap();
    assert!(matches!(
        replay,
        hf_domain::task_lifecycle::CancelRequestOutcome::AlreadyRequested(_)
    ));
    assert!(
        driver
            .finish(
                ProcessExit::Code(0),
                hf_domain::task_runtime::CaptureLoss::None
            )
            .terminal
    );
    assert_eq!(driver.wait_finished(), ProcessExit::Code(0));
}
