#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The open stage of a run on an existing, empty, own-lock-only or missing root, and the
//! refusal of every other root before anything is recorded.
//!
//! Each case calls the dispatcher's classify-acquire loop (`open_checked`) after one real
//! admission, so the stage is exercised without the launch that follows it.
use super::{
    caller_source::Effect,
    harness::{Ctx, dispatcher_hooks, open_reader, request, require_clean_environment},
    refused_roots::refused_roots,
    serial_case,
};
use crate::task_runtime::{
    dispatch_failure::LAUNCH_RESERVE,
    dispatch_open::{Open, open_checked},
    dispatch_request::{self, Admitted},
};
use hf_application::ctl::{
    state_inspect::{RootClass, StorePolicy, classify_root},
    task_run::RunFailure,
};
use hf_domain::ctl::{
    inspect::{InspectReason, InspectStatus},
    state_root::StateRoot,
};
use hf_interfaces::ctl::state_codec::JsonStateCodec;
use hf_platform::ctl::state_observer::FsStateObserver;
use hf_storage::Store;
use std::{
    any::Any,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    time::{Duration, Instant},
};

pub(super) struct Env {
    pub ctx: Ctx,
    pub admitted: Admitted,
    _hooks: Vec<Box<dyn Any>>,
}
/// One admitted run: the scripted caller, the fake backend and a real admission.
pub(super) fn env(name: &str) -> Env {
    let ctx = Ctx::new(name);
    let hooks = dispatcher_hooks(&ctx, None);
    let admitted =
        dispatch_request::admit(&request(&ctx), Instant::now() + Duration::from_secs(180))
            .expect("admission");
    Env {
        ctx,
        admitted,
        _hooks: hooks,
    }
}
pub(super) fn state_root(path: &Path) -> StateRoot {
    StateRoot::from_normalized(path.to_str().unwrap().into())
}
pub(super) fn private_dir(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
/// Opens `path` through the dispatcher's loop; busy roots are retried for `retry`.
pub(super) fn open(env: &Env, path: &Path, retry: Duration) -> Result<Store, RunFailure> {
    let root = state_root(path);
    let now = Instant::now();
    open_checked(&Open {
        root: &root,
        admitted: &env.admitted,
        deadline: now + retry + LAUNCH_RESERVE + Duration::from_secs(30),
        cutoff: now + retry,
    })
}
pub(super) fn refusal(result: Result<Store, RunFailure>) -> RunFailure {
    match result {
        Ok(_) => panic!("expected a refusal, got a store"),
        Err(failure) => failure,
    }
}
fn state_reason(failure: RunFailure) -> (InspectStatus, InspectReason) {
    match failure {
        RunFailure::State(inspection) => (inspection.status, inspection.reason),
        other => panic!("expected a state refusal, got {other:?}"),
    }
}
/// Name, inode, mode and bytes of every entry directly below `root`, sorted.
fn listing(root: &Path) -> Vec<(String, u64, u32, Vec<u8>)> {
    let mut found: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let meta = fs::symlink_metadata(entry.path()).unwrap();
            let bytes = if meta.is_file() {
                fs::read(entry.path()).unwrap()
            } else {
                Vec::new()
            };
            (
                entry.file_name().to_string_lossy().into_owned(),
                meta.ino(),
                meta.mode() & 0o7777,
                bytes,
            )
        })
        .collect();
    found.sort();
    found
}
fn classified(path: &Path) -> RootClass {
    classify_root(
        &FsStateObserver,
        &JsonStateCodec,
        StorePolicy {
            schema_version: hf_storage::SCHEMA_VERSION,
            application_id: hf_storage::APPLICATION_ID,
        },
        &state_root(path),
    )
}
fn reads_see_a_ready_store(path: &Path) {
    assert_eq!(classified(path), RootClass::MarkedStore);
    let store = open_reader(path);
    assert!(
        store
            .task_dataset_present(Instant::now() + Duration::from_secs(5))
            .unwrap()
    );
}

fn an_empty_root_is_initialized_in_place(env: &Env) {
    let root = env.ctx.dir.join("an_empty_root_is_initialized_in_place");
    private_dir(&root);
    let inode = fs::metadata(&root).unwrap().ino();
    let store = open(env, &root, Duration::from_secs(5)).unwrap_or_else(|f| panic!("{f:?}"));
    drop(store);
    assert_eq!(
        fs::metadata(&root).unwrap().ino(),
        inode,
        "the root keeps its inode"
    );
    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    reads_see_a_ready_store(&root);
}

fn a_root_holding_only_this_engines_locks_is_initialized_in_place(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_root_holding_only_this_engines_locks_is_initialized_in_place");
    private_dir(&root);
    for name in ["store.lock", "io.lock"] {
        fs::write(root.join(name), b"").unwrap();
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let locks = listing(&root);
    assert_eq!(classified(&root), RootClass::Empty);
    drop(open(env, &root, Duration::from_secs(5)).unwrap_or_else(|f| panic!("{f:?}")));
    let after = listing(&root);
    for lock in &locks {
        assert!(
            after
                .iter()
                .any(|entry| entry.0 == lock.0 && entry.1 == lock.1),
            "{} keeps its inode",
            lock.0
        );
    }
    reads_see_a_ready_store(&root);
}

fn a_missing_root_is_created_private_and_initialized(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_missing_root_is_created_private_and_initialized");
    assert!(!root.exists());
    drop(open(env, &root, Duration::from_secs(5)).unwrap_or_else(|f| panic!("{f:?}")));
    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    reads_see_a_ready_store(&root);
}

fn an_initialized_store_is_opened_and_left_as_it_is(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("an_initialized_store_is_opened_and_left_as_it_is");
    drop(open(env, &root, Duration::from_secs(5)).unwrap_or_else(|f| panic!("{f:?}")));
    let before = listing(&root)
        .into_iter()
        .map(|e| (e.0, e.1))
        .collect::<Vec<_>>();
    drop(open(env, &root, Duration::from_secs(5)).unwrap_or_else(|f| panic!("{f:?}")));
    let after = listing(&root)
        .into_iter()
        .map(|e| (e.0, e.1))
        .collect::<Vec<_>>();
    assert_eq!(before, after, "no file was added, replaced or removed");
}

fn every_other_root_is_refused_with_the_reads_reason_and_left_untouched(env: &Env) {
    for (name, root, status, reason) in refused_roots(&env.ctx.dir) {
        let before = listing(&root);
        let failure = refusal(open(env, &root, Duration::from_secs(5)));
        assert_eq!(state_reason(failure.clone()), (status, reason), "{name}");
        // The same inspection a read of this root gives, field for field.
        match (&failure, classified(&root)) {
            (RunFailure::State(run), RootClass::Refused(read)) => {
                assert_eq!(run, &read, "{name}");
            }
            (_, other) => panic!("{name}: reads classified {other:?}"),
        }
        assert_eq!(listing(&root), before, "{name}: nothing created or changed");
        assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700, "{name}");
    }
    assert_eq!(env.ctx.fake.starts(), 0, "no spawn");
}

fn a_hard_linked_own_lock_is_refused_by_the_lease_and_nothing_is_created(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_hard_linked_own_lock_is_refused_by_the_lease_and_nothing_is_created");
    private_dir(&root);
    fs::write(root.join("store.lock"), b"").unwrap();
    fs::hard_link(root.join("store.lock"), env.ctx.dir.join("alias")).unwrap();
    // The predicate calls it empty; the lease refuses a lock with two names.
    assert_eq!(classified(&root), RootClass::Empty);
    let failure = refusal(open(env, &root, Duration::from_secs(5)));
    match failure {
        RunFailure::Refused(text) => {
            assert!(text.contains("could not be initialized"), "{text}");
            assert!(text.contains("invalid root"), "{text}");
            assert!(text.contains(root.to_str().unwrap()), "{text}");
        }
        other => panic!("{other:?}"),
    }
    let names: Vec<_> = listing(&root).into_iter().map(|e| e.0).collect();
    assert_eq!(names, ["store.lock"], "no store file and no second lock");
}

fn a_loose_or_symlinked_empty_root_is_refused_before_it_is_touched(env: &Env) {
    let root = env
        .ctx
        .dir
        .join("a_loose_or_symlinked_empty_root_is_refused_before_it_is_touched");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let RunFailure::Refused(text) = refusal(open(env, &root, Duration::from_secs(5))) else {
        panic!("a refusal");
    };
    assert!(text.contains("allows group or other access"), "{text}");
    assert!(text.contains("No state was changed."), "{text}");
    assert!(
        listing(&root).is_empty(),
        "nothing created, mode left to the user"
    );
    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o755);
    let real = env.ctx.dir.join("real");
    private_dir(&real);
    let link = env.ctx.dir.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let RunFailure::Refused(text) = refusal(open(env, &link, Duration::from_secs(5))) else {
        panic!("a refusal");
    };
    assert!(text.contains("non-symlinked directory"), "{text}");
    assert!(listing(&real).is_empty());
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_changed_caller_is_refused_before_an_empty_root_is_initialized() {
    super::cancel_subprocess::require_case(
        "task_runtime::tests::open_stage::a_changed_caller_is_refused_before_an_empty_root_is_initialized",
    );
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("open-caller");
    let hooks = dispatcher_hooks(&ctx, None);
    let admitted =
        dispatch_request::admit(&request(&ctx), Instant::now() + Duration::from_secs(180)).unwrap();
    // The next observation of this process is the dispatcher's re-observation.
    ctx.scripted.rule(
        std::process::id(),
        2,
        Effect::Restart(ctx.chain.parent.pid()),
    );
    let env = Env {
        ctx,
        admitted,
        _hooks: hooks,
    };
    let root = env
        .ctx
        .dir
        .join("a_loose_or_symlinked_empty_root_is_refused_before_it_is_touched");
    private_dir(&root);
    let failure = refusal(open(&env, &root, Duration::from_secs(5)));
    assert!(matches!(failure, RunFailure::Refused(_)), "{failure:?}");
    assert!(listing(&root).is_empty(), "no lock file, no store file");
    // The same for a missing root: it is not created.
    let missing = env.ctx.dir.join("never");
    env.ctx.scripted.rule(
        std::process::id(),
        3,
        Effect::Restart(env.ctx.chain.parent.pid()),
    );
    let failure = refusal(open(&env, &missing, Duration::from_secs(5)));
    assert!(matches!(failure, RunFailure::Refused(_)), "{failure:?}");
    assert!(!missing.exists());
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn open_stage_cases() {
    super::cancel_subprocess::require_case("task_runtime::tests::open_stage::open_stage_cases");
    let _serial = serial_case();
    require_clean_environment();
    // One admission serves every case: hashing the test binary takes seconds.
    let env = env("open-stage");
    an_empty_root_is_initialized_in_place(&env);
    a_root_holding_only_this_engines_locks_is_initialized_in_place(&env);
    a_missing_root_is_created_private_and_initialized(&env);
    an_initialized_store_is_opened_and_left_as_it_is(&env);
    every_other_root_is_refused_with_the_reads_reason_and_left_untouched(&env);
    a_hard_linked_own_lock_is_refused_by_the_lease_and_nothing_is_created(&env);
    a_loose_or_symlinked_empty_root_is_refused_before_it_is_touched(&env);
}
