#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The settlement command parses first and refuses marked callers before inspecting state.
mod ctl_reads_store_support;
mod ctl_workflow_support;

use ctl_workflow_support::{Ran, Scratch};
use hf_domain::workflow::json::Json;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::SystemTime,
};

const REQUIRED: &[&str] = &[
    "launch-settle",
    "--task-id",
    "123e4567-e89b-42d3-a456-426614174000",
    "--confirm-uncertain",
];
const MARKER_MESSAGE: &str = "HARFLOW_TASK_ID, PB_TASK_ID or a worker depth is set; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
const ORACLE: &str = include_str!("fixtures/launch_settle_oracle/scenarios.json");
type Tree = BTreeMap<PathBuf, (bool, u64, Option<SystemTime>)>;

struct StoreSnapshot {
    tree: Tree,
    database: Vec<u8>,
    wal: Option<Vec<u8>>,
}

fn store_snapshot(scratch: &Scratch) -> StoreSnapshot {
    let root = scratch.root();
    StoreSnapshot {
        tree: scratch.tree(),
        database: fs::read(root.join("store.sqlite3")).unwrap(),
        wal: fs::read(root.join("store.sqlite3-wal")).ok(),
    }
}

fn assert_store_read_only(scratch: &Scratch, before: &StoreSnapshot) {
    let root = scratch.root();
    let mut after = scratch.tree();
    let shm = root.join("store.sqlite3-shm");
    if let (Some(original), Some(current)) = (before.tree.get(&shm), after.get_mut(&shm)) {
        assert_eq!((original.0, original.1), (current.0, current.1));
        current.2.clone_from(&original.2);
    }
    assert_eq!(after, before.tree);
    assert_eq!(
        fs::read(root.join("store.sqlite3")).unwrap(),
        before.database,
        "command changed the durable database"
    );
    assert_eq!(
        fs::read(root.join("store.sqlite3-wal")).ok(),
        before.wal,
        "command changed the write-ahead log"
    );
}

fn oracle(name: &str) -> Json {
    let scenarios = hf_interfaces::workflow::json_text::parse(ORACLE).unwrap();
    scenarios
        .as_array()
        .unwrap()
        .iter()
        .find(|scenario| field(scenario, "name").as_str() == Some(name))
        .unwrap()
        .clone()
}

fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .unwrap_or_else(|| panic!("missing {key} in {value:?}"))
}

fn json_text(text: &str) -> Json {
    hf_interfaces::workflow::json_text::parse(text).unwrap()
}

fn json_string(value: &Json) -> &str {
    value.as_str().unwrap()
}

fn json_integer(value: &Json) -> String {
    value.as_int().unwrap().text()
}

fn run_marked(scratch: &Scratch, args: &[&str], key: &str, value: &str) -> Ran {
    ctl_workflow_support::ctl_env(scratch, args, b"", &[(key, value)])
}

fn run_marked_json(scratch: &Scratch, args: &[&str], key: &str, value: &str) -> Ran {
    let mut json_args = args.to_vec();
    json_args.push("--json");
    run_marked(scratch, &json_args, key, value)
}

fn run_json(scratch: &Scratch, args: &[&str]) -> Ran {
    let mut json_args = args.to_vec();
    json_args.push("--json");
    ctl_workflow_support::ctl_env(scratch, &json_args, b"", &[])
}

fn assert_marker_refusal(ran: &Ran) {
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.stderr.contains(MARKER_MESSAGE),
        "marker refusal was not returned: {ran:?}"
    );
    assert!(
        !ran.stdout.contains("caller_undecidable"),
        "marker presence must retain the agent classification: {ran:?}"
    );
}

fn assert_caller_refusal(ran: &Ran, code: &str, detail: &str) {
    assert_eq!(ran.code, 1, "{ran:?}");
    let document = json_text(&ran.stdout);
    let error = field(&document, "error");
    assert_eq!(json_string(field(error, "code")), code, "{ran:?}");
    let message = json_string(field(error, "message"));
    assert!(
        message.starts_with("Only a verified human may settle an uncertain launch: "),
        "{ran:?}"
    );
    assert!(message.ends_with(detail), "{ran:?}");
    assert_eq!(
        ran.stderr,
        format!("harflow-ctl: error: {message}\n"),
        "{ran:?}"
    );
}

#[test]
fn parser_errors_precede_markers_and_do_not_inspect_or_create_state() {
    let scratch = Scratch::new("settle-parser-first");
    for args in [
        vec!["launch-settle", "--json"],
        vec![
            "launch-settle",
            "--task-id",
            "123e4567-e89b-42d3-a456-426614174000",
            "--json",
        ],
    ] {
        let before = scratch.tree();
        let ran = run_marked(&scratch, &args, "HARFLOW_TASK_ID", "");
        assert_eq!(ran.code, 2, "{args:?}: {ran:?}");
        assert!(
            ran.stderr.contains("the following arguments are required:"),
            "expected parser error: {ran:?}"
        );
        assert!(!ran.stdout.contains("agent_caller"), "{ran:?}");
        assert_eq!(scratch.tree(), before, "{args:?}");
        assert!(!scratch.root().exists(), "{args:?} created the root");
    }
}

#[test]
fn all_four_present_markers_refuse_before_missing_root_inspection() {
    let scratch = Scratch::new("settle-markers");
    let expected = oracle("empty HARFLOW_TASK_ID refuses before resolving a missing root");
    for key in ["HARFLOW_TASK_ID", "PB_TASK_ID", "HARFLOW_DEPTH", "PB_DEPTH"] {
        for value in ["", "malformed marker", "123"] {
            let before = scratch.tree();
            let ran = run_marked_json(&scratch, REQUIRED, key, value);
            assert_marker_refusal(&ran);
            let document = json_text(&ran.stdout);
            assert_eq!(
                ran.code.to_string(),
                json_integer(field(&expected, "exit")),
                "{key}={value:?}: {ran:?}"
            );
            assert_eq!(
                json_string(field(field(&document, "error"), "code")),
                json_string(field(&expected, "error_code")),
                "{ran:?}"
            );
            assert_eq!(
                json_string(field(field(&document, "error"), "message")),
                json_string(field(&expected, "error_message")),
                "{ran:?}"
            );
            assert_eq!(
                ran.stderr,
                json_string(field(&expected, "stderr")),
                "{ran:?}"
            );
            assert_eq!(json_integer(field(&document, "v")), "1", "{ran:?}");
            assert_eq!(scratch.tree(), before, "{key}={value:?}");
            assert!(!scratch.root().exists(), "{key}={value:?} created root");
        }
    }
    let plain = run_marked(&scratch, REQUIRED, "HARFLOW_TASK_ID", "");
    assert_marker_refusal(&plain);
    assert!(plain.stdout.is_empty(), "{plain:?}");
    assert_eq!(
        plain.stderr,
        json_string(field(&expected, "stderr")),
        "{plain:?}"
    );
    assert!(!scratch.root().exists());
}

#[test]
fn marker_refusal_precedes_corrupt_and_foreign_root_inspection() {
    for kind in ["corrupt", "foreign"] {
        let scratch = Scratch::new(&format!("settle-{kind}-root"));
        std::fs::create_dir_all(scratch.root()).unwrap();
        let contents = if kind == "corrupt" {
            ("io.lock", "not a valid lock")
        } else {
            ("foreign-state", "preserve")
        };
        std::fs::write(scratch.root().join(contents.0), contents.1).unwrap();
        let before = scratch.tree();
        let ran = run_marked_json(&scratch, REQUIRED, "PB_DEPTH", "");
        assert_marker_refusal(&ran);
        assert_eq!(scratch.tree(), before, "{kind} root changed");
    }
}

#[test]
fn non_unicode_marker_is_present_and_refuses_before_root_inspection() {
    let scratch = Scratch::new("settle-marker-bytes");
    let output = Command::new(env!("CARGO_BIN_EXE_harflow-ctl"))
        .args(REQUIRED)
        .arg("--json")
        .current_dir(scratch.base.join("work"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", scratch.base.join("home"))
        .env("HARFLOW_STATE_ROOT", scratch.root())
        .env("PB_TASK_ID", OsString::from_vec(vec![b'x', 0xff]))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let ran = Ran {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    };
    assert_marker_refusal(&ran);
    let document = json_text(&ran.stdout);
    assert_eq!(
        json_string(field(field(&document, "error"), "code")),
        "agent_caller",
        "{ran:?}"
    );
    assert!(!scratch.root().exists());
}

#[test]
fn root_only_markers_do_not_turn_a_direct_caller_into_an_agent() {
    let scratch = Scratch::new("settle-root-only-markers");
    {
        let _lease = ctl_reads_store_support::exclusive();
        let store = ctl_reads_store_support::store(&scratch.root());
        drop(store);
    }
    let expected = oracle("Rust-specific direct caller is refused while settlement is unavailable");
    for key in ["HARFLOW_ROOT_TASK_ID", "PB_ROOT_TASK_ID"] {
        let before = store_snapshot(&scratch);
        let ran = run_marked_json(&scratch, REQUIRED, key, "set");
        assert_eq!(
            ran.code.to_string(),
            json_integer(field(&expected, "exit")),
            "{key}: {ran:?}"
        );
        let document = json_text(&ran.stdout);
        assert_eq!(
            json_string(field(field(&document, "error"), "code")),
            json_string(field(&expected, "error_code")),
            "{ran:?}"
        );
        assert_eq!(
            json_string(field(field(&document, "error"), "message")),
            json_string(field(&expected, "error_message")),
            "{ran:?}"
        );
        assert_eq!(
            ran.stderr,
            json_string(field(&expected, "stderr")),
            "{ran:?}"
        );
        assert!(!ran.stdout.contains("agent_caller"), "{ran:?}");
        assert_store_read_only(&scratch, &before);
    }
}

fn add_related_caller(scratch: &Scratch, with_identity: bool) {
    use hf_application::process::IdentityPort;
    use hf_storage::FixtureProcess;

    let _lease = ctl_reads_store_support::exclusive();
    let store = ctl_reads_store_support::store(&scratch.root());
    let pid = std::process::id();
    let start = with_identity.then(|| {
        hf_platform::process::MacIdentity
            .identity(pid)
            .expect("observe the test process identity")
    });
    let mut row = ctl_reads_store_support::task(101, "running", None, 1, "/fixture");
    row.process = Some(FixtureProcess { pid, start });
    store
        .add_task_fixture(&row, ctl_reads_store_support::later())
        .unwrap();
}

#[test]
fn related_live_agent_refuses_before_the_missing_target_is_resolved() {
    let scratch = Scratch::new("settle-related-agent");
    add_related_caller(&scratch, true);
    let before = store_snapshot(&scratch);
    let ran = run_json(&scratch, REQUIRED);
    assert_caller_refusal(&ran, "agent_caller", "an agent caller was detected");
    assert_store_read_only(&scratch, &before);
}

#[test]
fn related_caller_without_identity_refuses_as_undecidable_before_target_resolution() {
    let scratch = Scratch::new("settle-related-unknown");
    add_related_caller(&scratch, false);
    let before = store_snapshot(&scratch);
    let ran = run_json(&scratch, REQUIRED);
    assert_caller_refusal(
        &ran,
        "caller_undecidable",
        "it could not be established that no agent is running this",
    );
    assert_store_read_only(&scratch, &before);
}

#[test]
fn unavailable_root_is_undecidable_without_creating_state_or_resolving_a_target() {
    let scratch = Scratch::new("settle-unavailable-root");
    let before = scratch.tree();
    let ran = run_json(&scratch, REQUIRED);
    assert_caller_refusal(
        &ran,
        "caller_undecidable",
        "it could not be established that no agent is running this",
    );
    assert_eq!(scratch.tree(), before);
    assert!(!scratch.root().exists());
}
