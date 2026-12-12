//! Caller authority of workflow definition save and delete, against a scripted caller chain:
//! recorded-task ancestry, unconfirmed or changed caller evidence and unreadable caller
//! records each refuse before any root is created and before any definition changes.
use super::{
    caller_source::Effect,
    harness::{Ctx, deadline, open_reader, require_clean_environment},
    serial_case,
};
use crate::{task_runtime::seams, workflow_catalog};
use hf_application::workflow::{ctl::CtlFailure, save::SaveExpectations};
use hf_domain::workflow::json::{Json, JsonObject};
use hf_platform::task_runtime::caller::{CallerLink, CallerObservation, InitAnchor};
use hf_storage::{CatalogTotals, Change};
use std::{fs, os::unix::fs::PermissionsExt, rc::Rc};

const VERSION: &str = hf_backends::backend_launch::CLAUDE_VERSION;
const AGENT: &str = "Cannot establish workflow ownership safely";
const UNCONFIRMED: &str =
    "Caller authority cannot be established: caller observation incomplete or changed";

fn isolated(name: &str) {
    super::cancel_subprocess::require_case(&format!(
        "task_runtime::tests::workflow_authority::{name}"
    ));
}

fn flow() -> JsonObject {
    let text = r#"{"name": "flow", "routing_mode": "explicit",
        "orchestrator": {"backend": "claude", "fallbacks": []},
        "nodes": [{"id": "start", "type": "start"},
          {"id": "work", "type": "agent", "role": "task", "purpose": "p", "instructions": "do it",
           "agent": {"backend": "claude", "fallbacks": []}, "freedom": "read_only",
           "execution_mode": "headless"},
          {"id": "end", "type": "end"}],
        "connections": [{"id": "c0", "source": "start", "target": "work"},
          {"id": "c1", "source": "work", "target": "end"}]}"#;
    match hf_interfaces::workflow::json_text::parse(text).unwrap() {
        Json::Object(object) => object,
        _ => panic!("not an object"),
    }
}

fn save(ctx: &Ctx) -> Result<JsonObject, CtlFailure> {
    let root =
        hf_domain::ctl::state_root::StateRoot::from_normalized(ctx.root().to_str().unwrap().into());
    workflow_catalog::save(&root, "flow", &flow(), &SaveExpectations::default())
}

fn delete(ctx: &Ctx) -> Result<(), CtlFailure> {
    let root =
        hf_domain::ctl::state_root::StateRoot::from_normalized(ctx.root().to_str().unwrap().into());
    workflow_catalog::delete(&root, "flow").map(|_| ())
}

fn refused(message: &str) -> Result<(), CtlFailure> {
    Err(CtlFailure::Refused(message.to_string()))
}

fn totals(ctx: &Ctx) -> CatalogTotals {
    open_reader(&ctx.root())
        .workflow_definitions_write(deadline(), |rows| {
            Ok::<_, hf_storage::Error>(Change::Unchanged(rows.totals()?))
        })
        .unwrap()
        .unwrap()
}

/// A root that holds a store and no recorded task, with one stored definition.
fn root_with_definition(ctx: &Ctx) {
    let _ = ctx.seed_unprepared("read", VERSION, "Run the scripted task.");
    let _caller = seams::install_caller(ctx.scripted.hook());
    save(ctx).unwrap();
    assert_eq!(totals(ctx).count, 1);
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn save_and_delete_refuse_a_caller_descended_from_a_recorded_task() {
    isolated("save_and_delete_refuse_a_caller_descended_from_a_recorded_task");
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("wf-ancestry");
    // The seeded preparation records a process of the scripted chain as a task participant.
    let seed = ctx.seed("read", VERSION);
    let _caller = seams::install_caller(ctx.scripted.hook());
    assert_eq!(save(&ctx).map(|_| ()), refused(AGENT));
    assert_eq!(delete(&ctx), refused(AGENT));
    assert_eq!(totals(&ctx), CatalogTotals { count: 0, bytes: 0 });
    assert_eq!(
        seed.evidence().revision,
        0,
        "the recorded task is untouched"
    );
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_ordinary_shell_caller_may_save_and_delete() {
    isolated("an_ordinary_shell_caller_may_save_and_delete");
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("wf-shell");
    root_with_definition(&ctx);
    let _caller = seams::install_caller(ctx.scripted.hook());
    assert_eq!(delete(&ctx), Ok(()));
    assert_eq!(totals(&ctx).count, 0);
}

fn one_link(uid: u32) -> CallerObservation {
    let boot = "abcdef01-2345-6789-abcd-ef0123456789";
    let identity = hf_domain::process::ProcessIdentity::new(800_001, 100, 1, boot.into()).unwrap();
    CallerObservation {
        chain: vec![CallerLink {
            identity,
            parent: 1,
            uid,
        }],
        init: InitAnchor {
            start_seconds: 1,
            start_microseconds: 1,
            boot_uuid: boot.into(),
            uid: 0,
        },
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_unconfirmed_caller_chain_refuses_without_creating_the_root() {
    isolated("an_unconfirmed_caller_chain_refuses_without_creating_the_root");
    let _serial = serial_case();
    require_clean_environment();
    let ctx = Ctx::new("wf-short");
    let caller = one_link(0);
    let _caller = seams::install_caller(Rc::new(move |_, _| Ok(caller.clone())));
    assert_eq!(save(&ctx).map(|_| ()), refused(UNCONFIRMED));
    assert_eq!(delete(&ctx), refused(UNCONFIRMED));
    assert!(!ctx.root().exists(), "no root");
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn an_unreadable_caller_record_refuses_without_creating_the_root() {
    isolated("an_unreadable_caller_record_refuses_without_creating_the_root");
    let _serial = serial_case();
    require_clean_environment();
    let me = std::process::id();
    for errno in [1, 3] {
        let ctx = Ctx::new(&format!("wf-fail{errno}"));
        let _caller = seams::install_caller(ctx.scripted.hook());
        ctx.scripted
            .rule(me, 1, Effect::Fail(ctx.chain.parent.pid(), errno));
        let failure = save(&ctx).unwrap_err();
        let CtlFailure::Refused(message) = failure else {
            panic!("{failure:?}")
        };
        assert!(
            message.starts_with("Caller authority cannot be established: "),
            "{message}"
        );
        assert!(!ctx.root().exists(), "no root");
    }
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_caller_that_changes_before_the_root_is_created_creates_nothing() {
    isolated("a_caller_that_changes_before_the_root_is_created_creates_nothing");
    let _serial = serial_case();
    require_clean_environment();
    let me = std::process::id();
    // Observation 1 admits the caller; observation 2 is the one made before creating.
    let ctx = Ctx::new("wf-change-fresh");
    let _caller = seams::install_caller(ctx.scripted.hook());
    ctx.scripted
        .rule(me, 2, Effect::Restart(ctx.chain.parent.pid()));
    assert_eq!(save(&ctx).map(|_| ()), refused(UNCONFIRMED));
    assert!(!ctx.root().exists(), "no root");
}

/// Caller observations a mutation makes, by name and order. An existing store: admission,
/// ancestry check, (save only) the check before anything can be created, the check before
/// the write. An empty root adds the re-observations of the in-place initialization.
const ADMISSION: usize = 1;
const ANCESTRY: usize = 2;
const SAVE_BEFORE_CREATION: usize = 3;

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_caller_that_changes_at_each_checkpoint_leaves_the_catalog_unchanged() {
    isolated("a_caller_that_changes_at_each_checkpoint_leaves_the_catalog_unchanged");
    let _serial = serial_case();
    require_clean_environment();
    let me = std::process::id();
    // (name, mutation is a save, checkpoint within the mutation)
    let checkpoints = [
        ("delete: ancestry check", false, ANCESTRY),
        ("delete: before the write", false, ANCESTRY + 1),
        ("save: ancestry check", true, ANCESTRY),
        ("save: before creation", true, SAVE_BEFORE_CREATION),
        ("save: before the write", true, SAVE_BEFORE_CREATION + 1),
    ];
    for (index, (stage, is_save, step)) in checkpoints.into_iter().enumerate() {
        let ctx = Ctx::new(&format!("wf-change{index}"));
        root_with_definition(&ctx);
        let before = totals(&ctx);
        let base = ctx.scripted.seen(me);
        let _caller = seams::install_caller(ctx.scripted.hook());
        ctx.scripted
            .rule(me, base + step, Effect::Restart(ctx.chain.parent.pid()));
        let outcome = if is_save {
            save(&ctx).map(|_| ())
        } else {
            delete(&ctx)
        };
        assert_eq!(outcome, refused(UNCONFIRMED), "{stage}");
        assert_eq!(totals(&ctx), before, "{stage}");
        assert_eq!(
            ctx.scripted.seen(me),
            base + step,
            "{stage} was the last check"
        );
    }
    let _ = ADMISSION;
}

#[test]
#[ignore = "run in a fresh process by the cancellation owner test runner"]
fn a_caller_that_changes_under_the_init_lease_creates_nothing_even_when_later_checks_pass() {
    isolated(
        "a_caller_that_changes_under_the_init_lease_creates_nothing_even_when_later_checks_pass",
    );
    let _serial = serial_case();
    require_clean_environment();
    let me = std::process::id();
    // An empty root: admission, check before creation, the re-observation before the
    // initialization, then the one made under the lease.
    let ctx = Ctx::new("wf-under-lease");
    fs::create_dir(ctx.root()).unwrap();
    fs::set_permissions(ctx.root(), fs::Permissions::from_mode(0o700)).unwrap();
    let _caller = seams::install_caller(ctx.scripted.hook());
    ctx.scripted
        .rule(me, 4, Effect::Restart(ctx.chain.parent.pid()));
    assert_eq!(save(&ctx).map(|_| ()), refused(UNCONFIRMED));
    // Only the lock files of the initialization remain: no store was created.
    let names: Vec<_> = fs::read_dir(ctx.root())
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
fn an_entropy_failure_refuses_a_save_and_changes_nothing() {
    isolated("an_entropy_failure_refuses_a_save_and_changes_nothing");
    let _serial = serial_case();
    require_clean_environment();
    let _entropy = workflow_catalog::seam::install_id_source(Rc::new(|| None));
    // An absent root stays absent.
    let ctx = Ctx::new("wf-entropy-absent");
    let _caller = seams::install_caller(ctx.scripted.hook());
    let CtlFailure::Refused(message) = save(&ctx).unwrap_err() else {
        panic!("not a refusal")
    };
    assert!(
        message.contains("workflow id cannot be generated"),
        "{message}"
    );
    assert!(!ctx.root().exists(), "no root");
    // An existing store keeps its catalog.
    let existing = Ctx::new("wf-entropy-existing");
    let _ = existing.seed_unprepared("read", VERSION, "Run the scripted task.");
    let _caller = seams::install_caller(existing.scripted.hook());
    let before = totals(&existing);
    assert!(save(&existing).is_err());
    assert_eq!(totals(&existing), before);
}
