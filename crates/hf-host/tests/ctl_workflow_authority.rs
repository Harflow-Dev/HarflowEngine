#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Caller markers refuse workflow save and delete before anything is created or changed.
//! Recorded-task ancestry and caller evidence are covered in the task runtime unit cases,
//! where the caller chain can be scripted.
mod ctl_workflow_support;
use ctl_workflow_support::{Scratch, ctl, ctl_env, definition, names, save, tree_under};

const TASK: &str = "123e4567-e89b-42d3-a456-426614174000";
const STALE: &str =
    "unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";

/// Environments a mutation must refuse, with the text of the refusal.
fn marked() -> Vec<(Vec<(&'static str, &'static str)>, String)> {
    let worker = format!("HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed; {STALE}");
    vec![
        (vec![("HARFLOW_TASK_ID", TASK)], worker.clone()),
        (
            vec![("PB_TASK_ID", TASK), ("HARFLOW_TASK_ID", TASK)],
            worker,
        ),
        (
            vec![("HARFLOW_TASK_ID", "not-a-task-id")],
            "unconfirmed".to_string(),
        ),
        (
            vec![("PB_TASK_ID", TASK)],
            "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID".to_string(),
        ),
        (
            vec![("HARFLOW_DEPTH", "x")],
            format!("HARFLOW_DEPTH is malformed; {STALE}"),
        ),
        (
            vec![("HARFLOW_DEPTH", "")],
            format!("HARFLOW_DEPTH is malformed; {STALE}"),
        ),
        (
            vec![("HARFLOW_DEPTH", "-1")],
            format!("HARFLOW_DEPTH is malformed; {STALE}"),
        ),
        (
            vec![("PB_DEPTH", "1.5")],
            format!("PB_DEPTH is malformed; {STALE}"),
        ),
    ]
}

fn mutations(scratch: &Scratch) -> Vec<Vec<String>> {
    let path = scratch.write("d.json", &definition("flow", None));
    vec![
        [
            "workflow-save",
            "flow",
            "--definition",
            path.as_str(),
            "--json",
        ]
        .map(String::from)
        .to_vec(),
        ["workflow-delete", "flow", "--json"]
            .map(String::from)
            .to_vec(),
    ]
}

fn run(scratch: &Scratch, args: &[String], env: &[(&str, &str)]) -> ctl_workflow_support::Ran {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    ctl_env(scratch, &args, b"", env)
}

#[test]
fn marked_callers_create_no_root_on_save_or_delete() {
    for (env, message) in marked() {
        let scratch = Scratch::new("auth-absent");
        for args in mutations(&scratch) {
            let before = scratch.tree();
            let ran = run(&scratch, &args, &env);
            assert_eq!(ran.code, 1, "{env:?} {args:?}: {ran:?}");
            assert!(ran.stderr.contains(&message), "{env:?}: {ran:?}");
            assert!(
                ran.stdout.contains("\"code\": \"workflow_error\""),
                "{ran:?}"
            );
            assert!(
                !scratch.root().exists(),
                "{env:?} {args:?} created the root"
            );
            assert_eq!(scratch.tree(), before, "{env:?} {args:?}");
        }
    }
}

#[test]
fn marked_callers_leave_an_existing_catalog_unchanged() {
    let scratch = Scratch::new("auth-store");
    let saved = save(&scratch, "flow", &definition("flow", None), &[]);
    assert_eq!(saved.code, 0, "{saved:?}");
    let listed = ctl(&scratch, &["workflow-list", "--json"]);
    let before = tree_under(&scratch.root());
    for (env, message) in marked() {
        for args in mutations(&scratch) {
            let ran = run(&scratch, &args, &env);
            assert_eq!(ran.code, 1, "{env:?} {args:?}: {ran:?}");
            assert!(ran.stderr.contains(&message), "{env:?}: {ran:?}");
            assert_eq!(tree_under(&scratch.root()), before, "{env:?} {args:?}");
        }
    }
    assert_eq!(
        ctl(&scratch, &["workflow-list", "--json"]).stdout,
        listed.stdout
    );
    assert_eq!(names(&scratch), ["flow"]);
}

#[test]
fn an_unmarked_caller_is_not_refused() {
    // The control for the cases above: only the markers differ.
    let scratch = Scratch::new("auth-control");
    let saved = save(&scratch, "flow", &definition("flow", None), &[]);
    assert_eq!(saved.code, 0, "{saved:?}");
    let deleted = ctl(&scratch, &["workflow-delete", "flow", "--json"]);
    assert_eq!(deleted.code, 0, "{deleted:?}");
    assert!(names(&scratch).is_empty());
}

#[test]
fn reads_create_nothing_on_an_absent_root() {
    // Reads follow the managed-read gate, not the mutation gate; they still create nothing.
    let scratch = Scratch::new("auth-read");
    let before = scratch.tree();
    let listed = ctl_env(&scratch, &["workflow-list", "--json"], b"", &[]);
    assert_eq!(listed.code, 0, "{listed:?}");
    assert!(!scratch.root().exists());
    assert_eq!(scratch.tree(), before);
}
