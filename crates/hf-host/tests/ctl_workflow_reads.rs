#![cfg(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `workflow-list`, `workflow-get` and `workflow-validate` over a catalog seeded straight into
//! the store, so they run wherever the store reads do. The tests that save or delete through
//! the public commands stay macOS-only until slice L6 (`ctl_workflow_forms`, `_authority`,
//! `_concurrency`, `_oracle`).
mod ctl_workflow_support;
use ctl_workflow_support::{
    FLOW_ID, Scratch, catalog_with_flow, ctl, ctl_env, definition, flow_stored, names,
    parent_definition, seed_id, tree_under, variant, with_rows,
};

#[test]
fn a_missing_root_lists_an_empty_catalog_and_creates_nothing() {
    let scratch = Scratch::new("reads-missing");
    let before = scratch.tree();
    let listed = ctl(&scratch, &["workflow-list", "--json"]);
    assert_eq!(listed.code, 0, "{listed:?}");
    assert!(listed.stdout.contains("\"workflows\": []"), "{listed:?}");
    let got = ctl(&scratch, &["workflow-get", "flow", "--json"]);
    assert_eq!(got.code, 1, "{got:?}");
    assert!(got.stderr.contains("Workflow flow not found"), "{got:?}");
    assert_eq!(scratch.tree(), before);
    assert!(!scratch.root().exists());
}

#[test]
fn a_catalog_seeded_into_a_new_root_is_read_without_any_save() {
    let scratch = Scratch::new("reads-new-root");
    assert!(!scratch.root().exists());
    with_rows(&scratch.root(), |rows| {
        let _ = rows.put("flow", flow_stored().as_bytes())?;
        Ok(())
    });
    assert_eq!(names(&scratch), ["flow"]);
    let got = ctl(&scratch, &["workflow-get", "flow", "--json"]);
    assert_eq!(got.code, 0, "{:.300}", got.stderr);
    assert!(
        got.stdout
            .contains(&format!("\"workflow_id\": \"{FLOW_ID}\""))
    );
}

#[test]
fn list_and_get_serve_the_seeded_definitions() {
    let scratch = Scratch::new("reads-seeded");
    let (text, id) = catalog_with_flow(&scratch);
    let other = variant(&text, &id, "other", &seed_id(7), None);
    with_rows(&scratch.root(), |rows| {
        let _ = rows.put("other", &other)?;
        Ok(())
    });
    assert_eq!(names(&scratch), ["flow", "other"]);
    let before = tree_under(&scratch.root()).len();
    let got = ctl(&scratch, &["workflow-get", "flow", "--json"]);
    assert_eq!(got.code, 0, "{:.300}", got.stderr);
    assert!(got.stdout.contains(&format!("\"workflow_id\": \"{id}\"")));
    assert!(got.stdout.contains("\"revision\": 1"));
    let plain = ctl(&scratch, &["workflow-get", "other"]);
    assert_eq!(plain.code, 0, "{:.300}", plain.stderr);
    assert!(
        plain
            .stdout
            .contains(&format!("\"workflow_id\": \"{}\"", seed_id(7)))
    );
    // A name is matched exactly; reading creates nothing.
    let wrong_case = ctl(&scratch, &["workflow-get", "FLOW", "--json"]);
    assert_eq!(wrong_case.code, 1, "{wrong_case:?}");
    assert!(wrong_case.stderr.contains("Workflow FLOW not found"));
    assert_eq!(tree_under(&scratch.root()).len(), before);
}

#[test]
fn validate_resolves_a_workflow_node_against_the_catalog() {
    let scratch = Scratch::new("reads-validate");
    let (_, id) = catalog_with_flow(&scratch);
    let known = parent_definition("parent", &id);
    let ran = ctl_env(
        &scratch,
        &["workflow-validate", "--definition", "-", "--json"],
        known.as_bytes(),
        &[],
    );
    assert_eq!(ran.code, 0, "{:.300}", ran.stderr);
    assert!(
        ran.stdout.contains("\"valid\": true"),
        "{:.300}",
        ran.stdout
    );
    let missing = parent_definition("parent", &"0".repeat(32));
    let ran = ctl_env(
        &scratch,
        &["workflow-validate", "--definition", "-", "--json"],
        missing.as_bytes(),
        &[],
    );
    assert_eq!(ran.code, 0, "{:.300}", ran.stderr);
    assert!(
        ran.stdout.contains("\"valid\": false"),
        "{:.300}",
        ran.stdout
    );
    assert!(
        ran.stdout.contains("\"missing_references\""),
        "{:.300}",
        ran.stdout
    );
}

#[test]
fn validate_without_a_workflow_node_never_reads_the_store() {
    let scratch = Scratch::new("reads-validate-plain");
    let ran = ctl_env(
        &scratch,
        &["workflow-validate", "--definition", "-", "--json"],
        definition("flow", None).as_bytes(),
        &[],
    );
    assert_eq!(ran.code, 0, "{:.300}", ran.stderr);
    assert!(
        ran.stdout.contains("\"valid\": true"),
        "{:.300}",
        ran.stdout
    );
    assert!(!scratch.root().exists(), "validation created the root");
}

#[test]
fn validate_accepts_input_of_exactly_one_mebibyte_from_a_file_and_stdin() {
    let scratch = Scratch::new("reads-edge-input");
    let empty = definition("flow", Some("")).len();
    let text = definition("flow", Some(&"a".repeat((1 << 20) - empty)));
    assert_eq!(text.len(), 1 << 20);
    let path = scratch.write("edge.json", &text);
    let from_file = ctl(
        &scratch,
        &["workflow-validate", "--definition", &path, "--json"],
    );
    assert_eq!(from_file.code, 0, "{:.300}", from_file.stderr);
    assert!(from_file.stdout.contains("\"valid\": true"));
    let from_stdin = ctl_env(
        &scratch,
        &["workflow-validate", "--definition", "-", "--json"],
        text.as_bytes(),
        &[],
    );
    assert_eq!(from_stdin.code, 0, "{:.300}", from_stdin.stderr);
    assert!(from_stdin.stdout.contains("\"valid\": true"));
}

#[test]
fn validate_refuses_an_over_limit_file() {
    let scratch = Scratch::new("reads-big-file");
    let empty = definition("flow", Some("")).len();
    let text = definition("flow", Some(&"a".repeat((1 << 20) + 1 - empty)));
    let path = scratch.write("big.json", &text);
    let ran = ctl(
        &scratch,
        &["workflow-validate", "--definition", &path, "--json"],
    );
    assert_eq!(ran.code, 1, "{:.300}", ran.stderr);
    assert!(
        ran.stderr
            .contains("Workflow definition is larger than 1048576 bytes")
    );
    assert!(
        ran.stdout.contains("\"code\": \"workflow_error\""),
        "{ran:?}"
    );
    assert!(!scratch.root().exists());
}

#[test]
fn validate_refuses_input_over_one_mebibyte_and_a_missing_file() {
    let scratch = Scratch::new("reads-input");
    let empty = definition("flow", Some("")).len();
    let text = definition("flow", Some(&"a".repeat((1 << 20) + 1 - empty)));
    assert_eq!(text.len(), (1 << 20) + 1);
    let ran = ctl_env(
        &scratch,
        &["workflow-validate", "--definition", "-", "--json"],
        text.as_bytes(),
        &[],
    );
    assert_eq!(ran.code, 1, "{:.300}", ran.stderr);
    assert!(
        ran.stderr
            .contains("Workflow definition is larger than 1048576 bytes"),
        "{:.300}",
        ran.stderr
    );
    let missing = scratch.base.join("work/none.json");
    let ran = ctl(
        &scratch,
        &[
            "workflow-validate",
            "--definition",
            missing.to_str().unwrap(),
        ],
    );
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stderr.contains("[Errno 2] No such file or directory"),
        "{ran:?}"
    );
    assert!(!scratch.root().exists());
}
