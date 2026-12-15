#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Resource repair refuses before changing or resolving any ledger target.
mod ctl_reads_store_support;
mod ctl_workflow_support;
#[path = "ctl_cleanup_refusals/support.rs"]
mod support;

use ctl_workflow_support::Scratch;
use support::*;

const ARGS: &[&str] = &["resources-repair"];
const VERB: &str = "repair the resource ledger";
const UNAVAILABLE: &str = "Resource ledger repair is unavailable.";
const UNDECIDABLE: &str = "Only a verified human may repair the resource ledger: it could not be established that no agent is running this";

#[test]
fn surplus_target_is_rejected_before_caller_or_store_resolution() {
    let scratch = Scratch::new("repair-extra-target");
    let ran = run(
        &scratch,
        &["resources-repair", TASK_ID, "--json"],
        &[("HARFLOW_TASK_ID", "")],
    );
    assert_usage(
        &ran,
        "harflow-ctl",
        &format!("unrecognized arguments: {TASK_ID}"),
    );
    assert!(!scratch.root().exists());
}

#[test]
fn verified_direct_caller_receives_unavailable_without_changing_the_store() {
    let scratch = Scratch::new("repair-direct");
    initialized_store(&scratch);
    let before = store_snapshot(&scratch);
    assert_refusal(&run_json(&scratch, ARGS), "invalid_params", UNAVAILABLE);
    assert_store_read_only(&scratch, &before);
    let plain = run(&scratch, ARGS, &[]);
    assert_eq!(plain.code, 1, "{plain:?}");
    assert!(plain.stdout.is_empty(), "{plain:?}");
    assert_eq!(plain.stderr, format!("harflow-ctl: error: {UNAVAILABLE}\n"));
    assert_store_read_only(&scratch, &before);
}

#[test]
fn related_agent_and_missing_identity_are_refused_without_changing_the_store() {
    for (identity, code, detail, label) in [
        (
            true,
            "agent_caller",
            "an agent caller was detected",
            "known",
        ),
        (
            false,
            "caller_undecidable",
            "it could not be established that no agent is running this",
            "unknown",
        ),
    ] {
        let scratch = Scratch::new(&format!("repair-caller-{label}"));
        add_related_caller(&scratch, identity);
        let before = store_snapshot(&scratch);
        assert_refusal(
            &run_json(&scratch, ARGS),
            code,
            &format!("Only a verified human may {VERB}: {detail}"),
        );
        assert_store_read_only(&scratch, &before);
    }
}

#[test]
fn missing_root_is_undecidable_and_markers_take_precedence_over_invalid_roots() {
    let scratch = Scratch::new("repair-missing-root");
    assert_refusal(&run_json(&scratch, ARGS), "caller_undecidable", UNDECIDABLE);
    assert!(!scratch.root().exists());
    let args = ["resources-repair", "--json"];
    for (env, code, message) in [
        (
            vec![("HARFLOW_STATE_ROOT", "relative")],
            "caller_undecidable",
            UNDECIDABLE.to_string(),
        ),
        (
            vec![("HARFLOW_STATE_ROOT", "relative"), ("HARFLOW_TASK_ID", "")],
            "agent_caller",
            marker_message(VERB),
        ),
    ] {
        let ran = run(&scratch, &args, &env);
        assert_refusal(&ran, code, &message);
        assert!(!scratch.root().exists(), "{ran:?}");
    }
}

#[test]
fn marker_refusals_leave_initialized_state_untouched() {
    let scratch = Scratch::new("repair-marked-store");
    initialized_store(&scratch);
    let before = store_snapshot(&scratch);
    for key in ["HARFLOW_TASK_ID", "PB_TASK_ID", "HARFLOW_DEPTH", "PB_DEPTH"] {
        for value in ["", "malformed marker"] {
            let ran = run_marked(&scratch, ARGS, key, value);
            assert_refusal(&ran, "agent_caller", &marker_message(VERB));
            assert_store_read_only(&scratch, &before);
        }
    }
}
