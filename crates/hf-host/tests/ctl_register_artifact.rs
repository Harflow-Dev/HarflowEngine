#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `harflow-ctl register-artifact` end to end: the built binary, a real store, and a task
//! whose process is this test process (the binary's ancestor). Covers the caller decision,
//! the marker gate, duplicates, the missing or empty root and the usage path.
mod ctl_register_support;
use ctl_register_support::{OTHER, Ran, Scratch, TASK, items, register, run, seed, seed_self};
use std::{fs, process::Stdio};

const NO_CALLER: &str = "Artifact registration requires a verified task caller";

/// The text of `"key": value` in a document written with Python's separators: a string
/// without its quotes (escapes untouched) or a bare number.
fn field(text: &str, key: &str) -> String {
    let marker = format!("\"{key}\": ");
    let start = text
        .find(&marker)
        .unwrap_or_else(|| panic!("{key} in {text}"))
        + marker.len();
    let rest = &text[start..];
    if let Some(quoted) = rest.strip_prefix('"') {
        let mut end = 0;
        let bytes = quoted.as_bytes();
        while bytes[end] != b'"' {
            end += if bytes[end] == b'\\' { 2 } else { 1 };
        }
        quoted[..end].to_owned()
    } else {
        rest.split([',', '\n', '}'])
            .next()
            .unwrap()
            .trim()
            .to_owned()
    }
}

fn failure(ran: &Ran) -> String {
    ran.stderr
        .trim_end()
        .strip_prefix("harflow-ctl: error: ")
        .unwrap_or(&ran.stderr)
        .to_owned()
}

/// `(exit code, error code, message)` of a `--json` refusal.
fn refusal(ran: &Ran) -> (i32, String, String) {
    (
        ran.code,
        field(&ran.stdout, "code"),
        field(&ran.stdout, "message"),
    )
}

fn sleeper() -> std::process::Child {
    std::process::Command::new("/bin/sleep")
        .arg("60")
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn a_descendant_of_the_recorded_task_registers_and_an_identical_request_returns_the_item() {
    let scratch = Scratch::new("success");
    let _store = seed_self(&scratch);
    let first = register(&scratch, "out/a.txt", &["--note", "hello"], &[]);
    assert_eq!((first.code, first.stderr.as_str()), (0, ""), "{first:?}");
    let path = format!("{}/repo/out/a.txt", scratch.base.display());
    assert_eq!(field(&first.stdout, "task_id"), TASK);
    assert_eq!(field(&first.stdout, "path"), path);
    assert_eq!(field(&first.stdout, "kind"), "report");
    assert_eq!(field(&first.stdout, "note"), "hello");
    assert_eq!(field(&first.stdout, "method"), "verified_process_lineage");
    assert_eq!(field(&first.stdout, "size"), "14");
    let order: Vec<usize> = [
        "artifact_id",
        "task_id",
        "path",
        "kind",
        "note",
        "registered_at",
        "provenance",
        "registered_observation",
    ]
    .iter()
    .map(|key| first.stdout.find(&format!("\"{key}\"")).unwrap())
    .collect();
    assert!(
        order.windows(2).all(|pair| pair[0] < pair[1]),
        "insertion order"
    );
    assert!(
        first.stdout.starts_with("{\n  \"artifact_id\": "),
        "indent=2"
    );
    // The same request again is the stored item, byte for byte.
    let again = register(&scratch, "out/a.txt", &["--note", "hello"], &[]);
    assert_eq!(
        (again.code, again.stdout.as_str()),
        (0, first.stdout.as_str())
    );
    // So is the absolute spelling of the same file.
    let absolute = register(&scratch, &path, &["--note", "hello"], &[]);
    assert_eq!(absolute.stdout, first.stdout);
    assert_eq!(items(&scratch).len(), 1);
    // A changed note is a new item.
    let other = register(&scratch, "out/a.txt", &["--note", "changed", "--json"], &[]);
    assert_eq!(other.code, 0, "{other:?}");
    assert!(
        other
            .stdout
            .starts_with("{\"v\": 1, \"result\": {\"artifact_id\": "),
        "{}",
        other.stdout
    );
    assert!(
        other
            .stdout
            .ends_with("\"format\": \"harflow.ctl\", \"product_version\": \"0.0.13+rust\"}\n")
    );
    assert_ne!(
        field(&other.stdout, "artifact_id"),
        field(&first.stdout, "artifact_id")
    );
    assert_eq!(items(&scratch).len(), 2);
}

#[test]
fn a_changed_file_registers_a_new_item_and_the_json_result_is_one_line() {
    let scratch = Scratch::new("changed");
    let _store = seed_self(&scratch);
    let first = register(&scratch, "out/a.txt", &["--json"], &[]);
    assert_eq!(first.code, 0, "{first:?}");
    assert_eq!(first.stdout.matches('\n').count(), 1);
    fs::write(
        scratch.base.join("repo/out/a.txt"),
        b"longer artifact bytes",
    )
    .unwrap();
    let second = register(&scratch, "out/a.txt", &["--json"], &[]);
    assert_ne!(
        field(&first.stdout, "artifact_id"),
        field(&second.stdout, "artifact_id")
    );
    assert_eq!(field(&second.stdout, "size"), "21");
    assert_eq!(items(&scratch).len(), 2);
}

#[test]
fn a_task_that_is_not_an_ancestor_leaves_the_caller_human() {
    let scratch = Scratch::new("human");
    let mut other = sleeper();
    let _store = seed(&scratch, "running", None, other.id());
    let ran = register(&scratch, "out/a.txt", &["--json"], &[]);
    let _ = other.kill();
    let _ = other.wait();
    assert_eq!(
        refusal(&ran),
        (1, "artifact_error".into(), NO_CALLER.into()),
        "{ran:?}"
    );
    assert!(items(&scratch).is_empty());
}

#[test]
fn the_marker_variants_pass_or_refuse_with_the_generic_gate_messages() {
    let scratch = Scratch::new("markers");
    let _store = seed_self(&scratch);
    let with = |env: &[(&str, &str)]| register(&scratch, "out/a.txt", &["--json"], env);
    // A matching hint, the legacy spelling and a root-only marker all pass.
    for env in [
        vec![("HARFLOW_TASK_ID", TASK)],
        vec![
            ("HARFLOW_TASK_ID", TASK),
            ("PB_TASK_ID", TASK),
            ("HARFLOW_DEPTH", "1"),
        ],
        vec![("HARFLOW_ROOT_TASK_ID", TASK)],
    ] {
        let ran = with(&env);
        assert_eq!(ran.code, 0, "{env:?}: {ran:?}");
    }
    let (code, kind, message) = refusal(&with(&[("HARFLOW_TASK_ID", OTHER)]));
    assert_eq!((code, kind.as_str()), (1, "caller_undecidable"));
    assert!(
        message.starts_with("HARFLOW_TASK_ID/PB_TASK_ID does not match the confirmed live caller"),
        "{message}"
    );
    let conflict = refusal(&with(&[("HARFLOW_TASK_ID", TASK), ("PB_TASK_ID", OTHER)]));
    assert!(
        conflict
            .2
            .starts_with("Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID;"),
        "{conflict:?}"
    );
    let depth = refusal(&with(&[("HARFLOW_DEPTH", "x")]));
    assert!(
        depth.1 == "caller_undecidable" && depth.2.starts_with("HARFLOW_DEPTH is malformed;"),
        "{depth:?}"
    );
    let empty = refusal(&with(&[("PB_DEPTH", "")]));
    assert!(empty.2.starts_with("PB_DEPTH is malformed;"), "{empty:?}");
}

#[test]
fn a_hint_with_no_related_task_and_a_root_only_marker_with_none_are_judged_differently() {
    let scratch = Scratch::new("no-related");
    let mut other = sleeper();
    let _store = seed(&scratch, "running", None, other.id());
    let root_only = register(
        &scratch,
        "out/a.txt",
        &["--json"],
        &[("HARFLOW_ROOT_TASK_ID", TASK)],
    );
    let signalled = register(
        &scratch,
        "out/a.txt",
        &["--json"],
        &[("HARFLOW_TASK_ID", TASK)],
    );
    let _ = other.kill();
    let _ = other.wait();
    assert_eq!(
        refusal(&root_only),
        (
            1,
            "artifact_error".into(),
            "Caller task identity is unverifiable".into()
        )
    );
    let (code, kind, message) = refusal(&signalled);
    assert_eq!((code, kind.as_str()), (1, "caller_undecidable"));
    assert!(
        message.starts_with("HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed;"),
        "{message}"
    );
}

#[test]
fn the_marker_gate_comes_before_the_note_check_and_a_unicode_note_at_the_bound_is_accepted() {
    let scratch = Scratch::new("order");
    let _store = seed_self(&scratch);
    let long = "x".repeat(4097);
    let gated = register(
        &scratch,
        "out/a.txt",
        &["--note", &long, "--json"],
        &[("HARFLOW_TASK_ID", OTHER)],
    );
    assert_eq!(refusal(&gated).1, "caller_undecidable");
    let plain = register(&scratch, "out/a.txt", &["--note", &long], &[]);
    assert_eq!(
        (plain.code, failure(&plain).as_str()),
        (1, "note must be a string of at most 4096 UTF-8 bytes")
    );
    let exact = "\u{e9}".repeat(2048);
    let accepted = register(&scratch, "out/a.txt", &["--note", &exact], &[]);
    assert_eq!(accepted.code, 0, "{accepted:?}");
    assert_eq!(items(&scratch).last().unwrap().note.len(), 4096);
}

#[test]
fn a_missing_empty_or_foreign_root_creates_nothing() {
    let scratch = Scratch::new("roots");
    let plain = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!((plain.code, failure(&plain).as_str()), (1, NO_CALLER));
    assert!(!scratch.root().exists(), "the root is not created");
    fs::create_dir(scratch.root()).unwrap();
    let empty = register(&scratch, "out/a.txt", &[], &[]);
    assert_eq!((empty.code, failure(&empty).as_str()), (1, NO_CALLER));
    assert_eq!(fs::read_dir(scratch.root()).unwrap().count(), 0);
    let signalled = register(
        &scratch,
        "out/a.txt",
        &["--json"],
        &[("HARFLOW_TASK_ID", TASK)],
    );
    assert_eq!(refusal(&signalled).1, "caller_undecidable");
    fs::write(scratch.root().join("stray"), b"x").unwrap();
    let foreign = register(&scratch, "out/a.txt", &["--json"], &[]);
    assert_eq!(foreign.code, 1, "{foreign:?}");
    assert!(
        foreign
            .stdout
            .replace("\": ", "\":")
            .contains("\"code\":\"state_incompatible\""),
        "{}",
        foreign.stdout
    );
    assert_eq!(fs::read_dir(scratch.root()).unwrap().count(), 1);
}

#[test]
fn usage_errors_exit_two_without_touching_the_store() {
    let scratch = Scratch::new("usage");
    let _store = seed_self(&scratch);
    let bare = run(&scratch, &["register-artifact"], &[]);
    assert_eq!(bare.code, 2);
    assert_eq!(
        bare.stderr,
        "harflow-ctl register-artifact: error: the following arguments are required: path, --kind\n"
    );
    let kind = run(
        &scratch,
        &["register-artifact", "a", "--kind", "bogus", "--json"],
        &[],
    );
    assert_eq!(kind.code, 2);
    assert!(
        kind.stdout
            .replace("\": ", "\":")
            .contains("\"code\":\"usage\""),
        "{}",
        kind.stdout
    );
    assert!(items(&scratch).is_empty());
}
