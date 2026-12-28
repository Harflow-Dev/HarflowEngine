//! Caller-policy refusals of the dispatcher, and where they fall relative to root creation.
use super::{
    caller_source::{Effect, Scripted},
    harness::{Ctx, deadline, dispatcher_hooks, open_reader, request, require_clean_environment},
    serial_case,
};
use crate::task_runtime::{
    Error, dispatch_policy, dispatch_request, run_for_ctl_exit, seams, store_options,
};
use hf_application::ctl::task_run::RunFailure;
use hf_domain::{
    ctl::state_root::StateRoot,
    launch_options::{ClaudePromptPolicy, StdinShape},
    py_int,
};
use hf_storage::{Limits, Store};
use std::{cell::Cell, rc::Rc};

fn isolated(name: &str) {
    super::cancel_subprocess::require_case(&format!("task_runtime::tests::caller_policy::{name}"));
}

fn run(ctx: &Ctx) -> Result<String, RunFailure> {
    let root = StateRoot::from_normalized(ctx.root().to_str().unwrap().into());
    run_for_ctl_exit(&root, &request(ctx))
}
fn assert_refused(result: Result<String, RunFailure>) {
    assert!(matches!(result, Err(RunFailure::Refused(_))), "{result:?}");
}
fn init_empty(ctx: &Ctx) {
    drop(
        Store::initialize_runtime(
            ctx.root(),
            Limits::default(),
            deadline(),
            hf_platform::lease::shared(),
            store_options::suppressed(),
        )
        .unwrap(),
    );
}
/// A hook at T0 that counts arrivals and fails them.
fn t0_counter() -> (Rc<Cell<usize>>, Rc<seams::DispatchHook>) {
    let count = Rc::new(Cell::new(0));
    let seen = count.clone();
    let hook = Rc::new(move |point: seams::DispatchPoint, _: &_| {
        if point != seams::DispatchPoint::AfterT0 {
            return Ok(());
        }
        seen.set(seen.get() + 1);
        Err(Error::Io(std::io::Error::other("injected failure")))
    });
    (count, hook)
}
fn candidates(ctx: &Ctx) -> usize {
    open_reader(&ctx.root())
        .runtime_mutation_candidates(
            &hf_interfaces::task_runtime::CanonicalLaunchValidator,
            64,
            deadline(),
        )
        .unwrap()
        .len()
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_refuses_detected_agent_ancestry() {
    isolated("run_refuses_detected_agent_ancestry");
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("anc");
    // The seeded preparation records PP as a participant of an agent task.
    let seed = ctx.seed("read", hf_backends::backend_launch::CLAUDE_VERSION);
    let (count, hook) = t0_counter();
    let _hooks = dispatcher_hooks(&ctx, Some(hook));
    assert_refused(run(&ctx));
    assert_eq!(count.get(), 0, "no launch");
    let evidence = seed.evidence();
    assert_eq!(evidence.revision, 0);
    assert_eq!(candidates(&ctx), 1, "no new preparation rows");
    assert_eq!(ctx.fake.starts(), 0);
    seed.assert_never_accepted();
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_refuses_unreadable_caller_inventory() {
    isolated("run_refuses_unreadable_caller_inventory");
    let _serial = serial_case();
    require_clean_environment();
    for errno in [1, 3] {
        let ctx = Ctx::new(&format!("inv{errno}"));
        let (count, hook) = t0_counter();
        let _hooks = dispatcher_hooks(&ctx, Some(hook));
        let parent = ctx.chain.parent.pid();
        ctx.scripted
            .rule(std::process::id(), 1, Effect::Fail(parent, errno));
        assert_refused(run(&ctx));
        assert!(!ctx.root().exists(), "no root");
        assert_eq!(count.get(), 0);
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_refuses_incomplete_ancestry() {
    isolated("run_refuses_incomplete_ancestry");
    let _serial = serial_case();
    require_clean_environment();
    let me = std::process::id();
    let (pp, _) = Scripted::pids();
    let cases: Vec<(&str, usize, Effect)> = vec![
        ("loop", 1, Effect::Reparent(pp, me)),
        ("boot", 1, Effect::BootFlip),
        ("short", 1, Effect::Reparent(me, 1)),
        ("recheck", 2, Effect::Restart(0)),
    ];
    for (name, nth, effect) in cases {
        let ctx = Ctx::new(&format!("inc-{name}"));
        let (count, hook) = t0_counter();
        let _hooks = dispatcher_hooks(&ctx, Some(hook));
        let effect = match effect {
            Effect::Restart(_) => Effect::Restart(ctx.chain.parent.pid()),
            other => other,
        };
        ctx.scripted.rule(me, nth, effect);
        assert_refused(run(&ctx));
        assert!(!ctx.root().exists(), "{name}: no root");
        assert_eq!(count.get(), 0, "{name}");
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_refuses_caller_change_at_final_observation() {
    isolated("run_refuses_caller_change_at_final_observation");
    let _serial = serial_case();
    require_clean_environment();
    let me = std::process::id();
    // Missing root: the change is seen only after the root was created and initialized.
    let ctx = Ctx::new("final-fresh");
    let (count, hook) = t0_counter();
    let _hooks = dispatcher_hooks(&ctx, Some(hook));
    ctx.scripted
        .rule(me, 3, Effect::Restart(ctx.chain.parent.pid()));
    assert_refused(run(&ctx));
    assert_eq!(count.get(), 0, "no T0, probe or spawn");
    assert!(ctx.root().exists(), "an initialized root remains");
    assert_eq!(candidates(&ctx), 0, "and it is empty");
    // Existing empty root.
    let ctx = Ctx::new("final-existing");
    init_empty(&ctx);
    let (count, hook) = t0_counter();
    let _hooks = dispatcher_hooks(&ctx, Some(hook));
    ctx.scripted
        .rule(me, 3, Effect::Restart(ctx.chain.parent.pid()));
    assert_refused(run(&ctx));
    assert_eq!(count.get(), 0);
    assert_eq!(candidates(&ctx), 0);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn run_refuses_caller_change_under_the_init_lease() {
    isolated("run_refuses_caller_change_under_the_init_lease");
    let _serial = serial_case();
    require_clean_environment();
    let me = std::process::id();
    // An empty root: observation 1 admits, 2 precedes the initialization, 3 is made under
    // the lease. Every later observation succeeds, so a retry would initialize the root.
    let ctx = Ctx::new("under-lease");
    std::fs::create_dir(ctx.root()).unwrap();
    std::fs::set_permissions(
        ctx.root(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let (count, hook) = t0_counter();
    let _hooks = dispatcher_hooks(&ctx, Some(hook));
    ctx.scripted
        .rule(me, 3, Effect::Restart(ctx.chain.parent.pid()));
    assert_refused(run(&ctx));
    assert_eq!(count.get(), 0, "no T0, probe or spawn");
    // Only the lock files of the initialization remain: no store was created.
    let names: Vec<_> = std::fs::read_dir(ctx.root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        names
            .iter()
            .all(|name| name == "store.lock" || name == "io.lock"),
        "{names:?}"
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn ordinary_shell_parent_is_not_agent_evidence() {
    isolated("ordinary_shell_parent_is_not_agent_evidence");
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("shell");
    let _hooks = dispatcher_hooks(&ctx, None);
    let admitted = dispatch_request::admit(&request(&ctx), deadline()).expect("admission");
    assert!(!ctx.root().exists(), "admission writes nothing");
    // An existing unrelated root.
    init_empty(&ctx);
    let store = open_reader(&ctx.root());
    dispatch_policy::inventory(&ctx.root(), &store, &admitted.caller, deadline())
        .expect("inventory");
    assert_eq!(candidates(&ctx), 0, "no T0");
}

#[test]
fn injected_dispatch_policy_binds_the_planned_shape_and_launch_metadata() {
    require_clean_environment();
    let ctx = Ctx::new("prompt-policy-dispatch");
    let _hooks = dispatcher_hooks(&ctx, None);
    let mut run = request(&ctx);
    run.prompt = "--option-shaped dispatcher prompt".into();
    run.max_turns = py_int::parse("3");

    let linux =
        dispatch_request::admit_with_policy(&run, deadline(), ClaudePromptPolicy::LinuxStdin)
            .expect("injected Linux dispatcher policy");
    let crate::task_runtime::idle_admission::Admission::Declared(declared) = &linux.admission
    else {
        panic!("declared launch");
    };
    assert_eq!(
        declared.backend,
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin)
    );
    assert_eq!(declared.shape, StdinShape::PipeOnce);
    let metadata = hf_interfaces::task_runtime::decode_metadata(&linux.metadata).unwrap();
    let launch = metadata.launch.expect("launch metadata");
    assert_eq!(
        launch.backend,
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::LinuxStdin)
    );
    assert_eq!(launch.shape, StdinShape::PipeOnce);

    let mac =
        dispatch_request::admit_with_policy(&run, deadline(), ClaudePromptPolicy::RecordedMac)
            .expect("injected recorded Mac dispatcher policy");
    let crate::task_runtime::idle_admission::Admission::Declared(declared) = &mac.admission else {
        panic!("declared launch");
    };
    assert_eq!(
        declared.backend,
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac)
    );
    assert_eq!(declared.shape, StdinShape::Positional);
    let metadata = hf_interfaces::task_runtime::decode_metadata(&mac.metadata).unwrap();
    let launch = metadata.launch.expect("launch metadata");
    assert_eq!(
        launch.backend,
        hf_domain::launch_options::LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac)
    );
    assert_eq!(launch.shape, StdinShape::Positional);
    assert!(!ctx.root().exists(), "admission does not write state");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn claude_dispatch_accepts_a_root_with_an_unrelated_codex_intent() {
    use hf_application::owner_runtime::DigestPort;
    use hf_domain::{
        launch_options::{LaunchBackend, LaunchOptions, TurnCap},
        process::ProcessIdentity,
        task_runtime::BackgroundRequirement,
    };
    use hf_interfaces::task_runtime::*;

    isolated("claude_dispatch_accepts_a_root_with_an_unrelated_codex_intent");
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("codex-inventory");
    let options = LaunchOptions {
        max_turns: TurnCap::new(3),
        ..LaunchOptions::legacy()
    };
    let mut seed = super::launch_seed::build(
        &ctx,
        "read",
        &options,
        "Inspect the repository",
        &Default::default(),
    );
    let digest = hf_storage::Sha256Digest;
    let declared = DeclaredLaunch {
        requirement: BackgroundRequirement::Required,
        launch: LaunchOptions::legacy(),
        shape: StdinShape::Positional,
        backend: LaunchBackend::Codex,
    };
    let configuration = configuration_digest(&digest, &declared).unwrap();
    let mut metadata = decode_metadata(&seed.intent.metadata).unwrap();
    let launch = metadata.launch.as_mut().unwrap();
    launch.options = declared.launch.clone();
    launch.shape = declared.shape;
    launch.backend = declared.backend;
    metadata.session = None;
    metadata.configuration_reference = configuration.as_str().into();
    seed.intent.metadata = encode_metadata(&metadata).unwrap();
    seed.intent.metadata_digest = digest.digest_parts(&[&seed.intent.metadata]);
    seed.invitation.metadata_digest = seed.intent.metadata_digest.clone();
    seed.invitation.session = None;
    seed.invitation.configuration_digest = configuration;
    seed.invitation.dispatcher =
        ProcessIdentity::new(999_999, 1, 0, seed.invitation.caller.boot_uuid().into()).unwrap();
    seed.preparation.payload =
        encode_declared_launch(&digest, &seed.invitation, &declared).unwrap();
    seed.preparation.digest = digest.digest_parts(&[&seed.preparation.payload]);
    super::launch_seed::prepare(&seed).unwrap();

    let (count, hook) = t0_counter();
    let _hooks = dispatcher_hooks(&ctx, Some(hook));
    assert!(run(&ctx).is_err());
    assert_eq!(count.get(), 1, "the new Claude dispatch reached T0");
    assert_eq!(ctx.fake.starts(), 0);
}
