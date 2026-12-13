#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Cancellation and resume by startup phase: before the task is published, after T2 with a
//! normal start, and after retention. Each case checks task visibility, whether the request
//! was recorded or adopted, and that resume refuses without starting an agent.
use super::{
    cancel_subprocess::require_case,
    control_busy::synthetic_caller,
    harness::{Act, Ctx, Outcome, Script, Seed, WriterConfig, drive_case},
    observer::observe,
    serial_case,
    startup_rig::{Delays, OwnerRig, Reply, reply_kind, secs},
};
use crate::task_runtime::{self, io, seams, seams::OwnerPoint};
use hf_application::ctl::task_control::CancelReply;
use hf_domain::{ctl::state_root::StateRoot, task_lifecycle::CancelRequestOutcome};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;
const STEPS: &str = "read,gate:a,init,text,result,eofwait,exit:0";

/// The owner rig records the test process as the owner, and the rig scripts its caller chain
/// from that process, so the control entry points would refuse a call from it as an agent
/// caller. A call made as an ordinary, fully observed caller replaces the scripted chain for
/// its duration.
fn uid_of(ctx: &Ctx) -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(&ctx.dir).unwrap().uid()
}
fn as_ordinary<T>(uid: u32, call: impl FnOnce() -> T) -> T {
    let caller = synthetic_caller(uid);
    let _guard = seams::install_caller(Rc::new(move |_, _| Ok(caller.clone())));
    call()
}
fn root_of(seed: &Seed) -> StateRoot {
    StateRoot::from_normalized(seed.root.to_str().unwrap().into())
}
fn requested(reply: &CancelReply) -> bool {
    matches!(reply.outcome, CancelRequestOutcome::Requested(_))
}
/// Resume refuses and no agent is started by the refusal.
fn assert_resume_refused(ctx: &Ctx, seed: &Seed) {
    // The count before the call, not a fixed number: a cancel adopted right after the spawn
    // can end the agent before it logs its start, so how many started is not pinned here.
    let before = ctx.fake.starts();
    let result = as_ordinary(uid_of(ctx), || {
        task_runtime::resume_task(&root_of(seed), seed.binding.task.as_str(), None)
    });
    assert!(result.is_err(), "{result:?}");
    assert_eq!(ctx.fake.starts(), before, "resume started an agent");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn before_publication_cancel_targets_nothing_and_resume_refuses() {
    require_case(
        "task_runtime::tests::startup_cancel::before_publication_cancel_targets_nothing_and_resume_refuses",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sc-before");
    let seed = ctx.seed(STEPS, VERSION);
    let delays = Delays {
        environment: secs(4.0),
        ..Delays::default()
    };
    let script = Rc::new(Script::default());
    let startup = Instant::now() + secs(2.0);
    let mut rig = OwnerRig::start(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &script,
        delays,
        startup,
    )
    .unwrap();
    assert!(
        rig.runtime.initialize().is_err(),
        "the start budget expired"
    );
    // No task row exists yet.
    assert_eq!(seed.task_status(), None);
    let cancel = as_ordinary(uid_of(&ctx), || {
        task_runtime::cancel_task(&root_of(&seed), seed.binding.task.as_str())
    });
    assert!(cancel.is_err(), "{cancel:?}");
    assert!(seed.evidence().cancel.is_none());
    assert_resume_refused(&ctx, &seed);
    assert_eq!(reply_kind(rig.finish(&ctx)), Reply::Nothing);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn after_a_normal_start_cancel_is_recorded_and_adopted() {
    require_case(
        "task_runtime::tests::startup_cancel::after_a_normal_start_cancel_is_recorded_and_adopted",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sc-normal");
    let seed = ctx.seed(STEPS, VERSION);
    let reply: Rc<RefCell<Option<CancelReply>>> = Rc::default();
    let uid = uid_of(&ctx);
    let (store, root, task, once) = (
        reply.clone(),
        root_of(&seed),
        seed.binding.task.as_str().to_owned(),
        Cell::new(false),
    );
    let request = Act::Pause(Box::new(move |_| {
        if !once.replace(true) {
            *store.borrow_mut() = Some(as_ordinary(uid, || {
                task_runtime::cancel_task(&root, &task).unwrap()
            }));
        }
    }));
    let script = Rc::new(Script::default()).on(OwnerPoint::BeforeCancelPoll, request);
    let _signal = seams::install_cancel_signal(Rc::new(|_, _| None));
    let config = WriterConfig::default();
    let mut rig = OwnerRig::start(
        &ctx,
        &seed,
        &config,
        &script,
        Delays::default(),
        io::startup_deadline(),
    )
    .unwrap();
    let outcome = drive_case(&mut rig.runtime);
    let started = reply_kind(rig.finish(&ctx));
    assert_eq!(outcome, Outcome::Settled(0));
    assert_eq!(started, Reply::Started);
    assert!(requested(reply.borrow().as_ref().expect("a cancel reply")));
    // Adopted: the lifecycle carries the intent and the task ended cancelled.
    assert_eq!(
        seed.evidence().cancel.map(|intent| intent.sequence),
        Some(1)
    );
    assert_eq!(seed.task_status().as_deref(), Some("cancelled"));
    assert_resume_refused(&ctx, &seed);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn after_retention_cancel_is_recorded_but_never_adopted() {
    require_case(
        "task_runtime::tests::startup_cancel::after_retention_cancel_is_recorded_but_never_adopted",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sc-retained");
    let seed = ctx.seed(STEPS, VERSION);
    let script = Rc::new(Script::default()).on(OwnerPoint::AfterT2, Act::Fail);
    let mut rig = OwnerRig::start(
        &ctx,
        &seed,
        &WriterConfig::default(),
        &script,
        Delays::default(),
        io::startup_deadline(),
    )
    .unwrap();
    let recorded: Rc<RefCell<Option<CancelReply>>> = Rc::default();
    let uid = uid_of(&ctx);
    let (store, root, task) = (
        recorded.clone(),
        root_of(&seed),
        seed.binding.task.as_str().to_owned(),
    );
    let probe = seed.probe.clone();
    let steps = Cell::new(0_u32);
    let (hook, findings) = observe(
        ctx.cleanup.clone(),
        Duration::from_secs(30),
        move |_| {
            *store.borrow_mut() = Some(as_ordinary(uid, || {
                task_runtime::cancel_task(&root, &task).unwrap()
            }));
        },
        move |_| {
            // Many retention steps after the request: a normal poll would have adopted it.
            steps.set(steps.get() + 1);
            (steps.get() >= 400).then(|| (probe.evidence().cancel, probe.task_status()))
        },
    );
    let _retained = seams::install_owner_retained(hook);
    let outcome = drive_case(&mut rig.runtime);
    assert_eq!(outcome, Outcome::Retained);
    let (adopted, status) = findings.take();
    assert!(requested(recorded.borrow().as_ref().unwrap()));
    assert!(adopted.is_none(), "retention never adopts a request");
    assert_eq!(status.as_deref(), Some("running"), "the task is visible");
    // The request is durable: a repeat is recognised, not accepted anew.
    let CancelRequestOutcome::Requested(request) =
        recorded.borrow().as_ref().unwrap().outcome.clone()
    else {
        panic!("the first request was recorded");
    };
    let replay = seed
        .store()
        .request_cancel(&request, super::harness::deadline())
        .unwrap();
    assert!(matches!(replay, CancelRequestOutcome::AlreadyRequested(_)));
    assert_resume_refused(&ctx, &seed);
    assert_eq!(reply_kind(rig.finish(&ctx)), Reply::Nothing);
}
