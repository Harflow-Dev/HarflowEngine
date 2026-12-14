use super::{ctl_reads_store_support, ctl_workflow_support};
use ctl_workflow_support::{Ran, Scratch};
use hf_domain::workflow::json::Json;
use std::{collections::BTreeMap, fs, path::PathBuf, time::SystemTime};

pub(super) const TASK_ID: &str = "123e4567-e89b-42d3-a456-426614174000";
const MARKER: &str = "HARFLOW_TASK_ID, PB_TASK_ID or a worker depth is set; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
type Tree = BTreeMap<PathBuf, (bool, u64, Option<SystemTime>)>;

pub(super) struct StoreSnapshot {
    tree: Tree,
    database: Vec<u8>,
    wal: Option<Vec<u8>>,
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

pub(super) fn run(scratch: &Scratch, args: &[&str], env: &[(&str, &str)]) -> Ran {
    ctl_workflow_support::ctl_env(scratch, args, b"", env)
}

pub(super) fn run_json(scratch: &Scratch, args: &[&str]) -> Ran {
    let mut json_args = args.to_vec();
    json_args.push("--json");
    run(scratch, &json_args, &[])
}

pub(super) fn run_marked(scratch: &Scratch, args: &[&str], key: &str, value: &str) -> Ran {
    let mut json_args = args.to_vec();
    json_args.push("--json");
    run(scratch, &json_args, &[(key, value)])
}

pub(super) fn assert_usage(ran: &Ran, program: &str, message: &str) {
    assert_eq!(ran.code, 2, "{ran:?}");
    let document = json_text(&ran.stdout);
    assert_eq!(
        field(&document, "v").as_int().unwrap().text(),
        "1",
        "{ran:?}"
    );
    let error = field(&document, "error");
    assert_eq!(json_string(field(error, "code")), "usage", "{ran:?}");
    assert_eq!(json_string(field(error, "message")), message, "{ran:?}");
    assert_eq!(ran.stderr, format!("{program}: error: {message}\n"));
}

pub(super) fn assert_refusal(ran: &Ran, code: &str, message: &str) {
    assert_eq!(ran.code, 1, "{ran:?}");
    let document = json_text(&ran.stdout);
    let error = field(&document, "error");
    assert_eq!(json_string(field(error, "code")), code, "{ran:?}");
    assert_eq!(json_string(field(error, "message")), message, "{ran:?}");
    assert_eq!(
        ran.stderr,
        format!("harflow-ctl: error: {message}\n"),
        "{ran:?}"
    );
}

pub(super) fn store_snapshot(scratch: &Scratch) -> StoreSnapshot {
    let root = scratch.root();
    StoreSnapshot {
        tree: scratch.tree(),
        database: fs::read(root.join("store.sqlite3")).unwrap(),
        wal: fs::read(root.join("store.sqlite3-wal")).ok(),
    }
}

pub(super) fn assert_store_read_only(scratch: &Scratch, before: &StoreSnapshot) {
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
        before.database
    );
    assert_eq!(
        fs::read(root.join("store.sqlite3-wal")).ok(),
        before.wal,
        "command changed the write-ahead log"
    );
}

pub(super) fn initialized_store(scratch: &Scratch) {
    let _lease = ctl_reads_store_support::exclusive();
    let store = ctl_reads_store_support::store(&scratch.root());
    drop(store);
}

pub(super) fn add_related_caller(scratch: &Scratch, with_identity: bool) {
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

pub(super) fn marker_message(verb: &str) -> String {
    format!("Only a verified human may {verb}: {MARKER}")
}
