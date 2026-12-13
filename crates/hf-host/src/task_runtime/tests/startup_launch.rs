#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The post-T0 launch window of the dispatcher: its own budget, separate from the pre-T0 run
//! budget, bounding the whole `dispatch_child::launch` call.
use super::{
    cancel_subprocess::require_case,
    harness::{Ctx, deadline, dispatcher_hooks, open_reader, request, require_clean_environment},
    serial_case,
    startup_rig::secs,
};
use crate::task_runtime::{
    Error, HeldRoot, dispatch::classify, dispatch_child, run_for_ctl_exit, seams,
};
use hf_application::ctl::task_run::RunFailure;
use hf_domain::ctl::state_root::StateRoot;
use hf_interfaces::task_runtime::encode_invitation;
use std::{
    cell::RefCell,
    os::unix::fs::PermissionsExt,
    rc::Rc,
    time::{Duration, Instant},
};

type Log = Rc<RefCell<Vec<&'static str>>>;

fn root_of(ctx: &Ctx) -> StateRoot {
    StateRoot::from_normalized(ctx.root().to_str().unwrap().into())
}
fn intents(ctx: &Ctx) -> usize {
    open_reader(&ctx.root())
        .runtime_mutation_candidates(
            &hf_interfaces::task_runtime::CanonicalLaunchValidator,
            64,
            deadline(),
        )
        .unwrap()
        .len()
}
fn logging_hooks(ctx: &Ctx, log: &Log, t0_fails: bool) -> Vec<Box<dyn std::any::Any>> {
    let at_t0 = log.clone();
    let fault = Rc::new(move |point: seams::DispatchPoint, _: &_| {
        if point != seams::DispatchPoint::AfterT0 {
            return Ok(());
        }
        at_t0.borrow_mut().push("t0");
        if t0_fails {
            return Err(Error::Io(std::io::Error::other("injected failure")));
        }
        Ok(())
    });
    let mut hooks = dispatcher_hooks(ctx, Some(fault));
    let run = log.clone();
    // Installed after `dispatcher_hooks`, whose 120 s run budget it replaces.
    hooks.push(Box::new(seams::install_budget(Rc::new(move || {
        run.borrow_mut().push("run_budget");
        Some(Duration::from_secs(120))
    }))));
    hooks
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_post_t0_budget_is_consulted_once_after_t0_and_bounds_the_launch() {
    require_case(
        "task_runtime::tests::startup_launch::the_post_t0_budget_is_consulted_once_after_t0_and_bounds_the_launch",
    );
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("sl-wiring");
    let log: Log = Rc::default();
    let _hooks = logging_hooks(&ctx, &log, false);
    let launch = log.clone();
    let _launch = seams::install_launch_budget(Rc::new(move || {
        launch.borrow_mut().push("launch_budget");
        Some(Duration::from_millis(300))
    }));
    let began = Instant::now();
    let result = run_for_ctl_exit(&root_of(&ctx), &request(&ctx));
    // The pre-T0 budget is read once, before T0; the post-T0 one once, after it.
    assert_eq!(*log.borrow(), ["run_budget", "t0", "launch_budget"]);
    assert!(
        matches!(&result, Err(RunFailure::Unknown(text)) if text.contains("Launch outcome is unknown")),
        "{result:?}"
    );
    assert_eq!(intents(&ctx), 1, "T0 was recorded before the launch");
    assert!(began.elapsed() < Duration::from_secs(60));
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_failure_at_t0_never_reaches_the_post_t0_budget() {
    require_case(
        "task_runtime::tests::startup_launch::a_failure_at_t0_never_reaches_the_post_t0_budget",
    );
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("sl-t0-fails");
    let log: Log = Rc::default();
    let _hooks = logging_hooks(&ctx, &log, true);
    let launch = log.clone();
    let _launch = seams::install_launch_budget(Rc::new(move || {
        launch.borrow_mut().push("launch_budget");
        Some(Duration::from_millis(300))
    }));
    let result = run_for_ctl_exit(&root_of(&ctx), &request(&ctx));
    assert!(matches!(result, Err(RunFailure::Unknown(_))), "{result:?}");
    assert_eq!(*log.borrow(), ["run_budget", "t0"]);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn the_two_budgets_are_independent_and_default_when_no_hook_answers() {
    require_case(
        "task_runtime::tests::startup_launch::the_two_budgets_are_independent_and_default_when_no_hook_answers",
    );
    let (pre, post) = (secs(15.0), secs(35.0));
    assert_eq!(seams::run_budget(pre), pre);
    assert_eq!(seams::launch_budget(post), post);
    let _run = seams::install_budget(Rc::new(|| Some(Duration::from_secs(2))));
    assert_eq!(seams::run_budget(pre), secs(2.0));
    assert_eq!(
        seams::launch_budget(post),
        post,
        "the run budget is not shared"
    );
    let _launch = seams::install_launch_budget(Rc::new(|| Some(Duration::from_secs(3))));
    assert_eq!(seams::launch_budget(post), secs(3.0));
    assert_eq!(seams::run_budget(pre), secs(2.0));
    let _silent = seams::install_launch_budget(Rc::new(|| None));
    assert_eq!(seams::launch_budget(post), post, "a hook without an answer");
}

/// An owner that never answers: records its pid and sleeps.
fn hanging_owner(ctx: &Ctx) -> (std::path::PathBuf, std::path::PathBuf) {
    let script = ctx.fake.bin.join("ctl-hang");
    let pidfile = ctx.dir.join("hang.pid");
    let text = format!(
        "#!/bin/sh\necho $$ > {}\nexec sleep 30\n",
        pidfile.display()
    );
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script, pidfile)
}
fn kill_recorded(pidfile: &std::path::Path) {
    if let Ok(text) = std::fs::read_to_string(pidfile) {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-KILL", text.trim()])
            .status();
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_launch_whose_owner_never_answers_ends_at_its_one_deadline_as_unknown() {
    require_case(
        "task_runtime::tests::startup_launch::a_launch_whose_owner_never_answers_ends_at_its_one_deadline_as_unknown",
    );
    let _serial = serial_case();
    let ctx = Ctx::new("sl-hang");
    let seed = ctx.seed("read", hf_backends::backend_launch::CLAUDE_VERSION);
    let (script, pidfile) = hanging_owner(&ctx);
    let hold = HeldRoot::open(&seed.root, &seed.invitation, deadline()).unwrap();
    let mut invitation = seed.invitation.clone();
    invitation.ctl.physical_path = script.to_str().unwrap().into();
    let payload = encode_invitation(&invitation).unwrap();
    let window = secs(1.5);
    let began = Instant::now();
    let result = dispatch_child::launch(
        &seed.root,
        hold,
        invitation,
        seed.intent.clone(),
        seed.env.clone(),
        began + window,
        &payload,
    );
    let elapsed = began.elapsed();
    kill_recorded(&pidfile);
    // One deadline covers spawn, send and the reply wait; the failure is the unknown outcome.
    let error = result.expect_err("the owner never replies");
    assert!(matches!(error, Error::Poisoned), "{error:?}");
    assert!(elapsed >= window && elapsed < secs(5.0), "{elapsed:?}");
    assert!(matches!(classify(error), RunFailure::Unknown(_)));
    assert_eq!(seed.task_status(), None);
}
