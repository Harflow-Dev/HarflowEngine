#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The documents of `register-artifact`: Python-compatible `json.dumps` text for the item
//! (plain and `--json`), the error documents and exit codes, and the usage path that never
//! reaches the services. Expected strings were produced with Python's `json.dumps`.
use hf_application::ctl::{
    artifact_register::{RegisterFailure, RegisterRequest, Registered},
    task_reads::{ReadError, StoreFailure},
};
use hf_domain::{
    ctl::{
        history::{ArtifactItem, Observation},
        identity::{HostIdentity, PRODUCT_VERSION},
        inspect::{InspectReason, InspectStatus, StateInspection},
        state_root::{InvalidStateRoot, StateRoot},
    },
    task_read::TaskId,
};
use hf_interfaces::ctl::dispatch::{CtlServices, Outcome, dispatch};
use serde_json::{Value, json};
use std::cell::RefCell;

const TASK: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

struct Services {
    result: Result<Registered, RegisterFailure>,
    calls: RefCell<Vec<RegisterRequest>>,
}
impl CtlServices for Services {
    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        Ok(StateRoot::from_normalized("/workspace/state".into()))
    }
    fn host_identity(&self) -> HostIdentity {
        HostIdentity::from_rust("macos", "aarch64")
    }
    fn inspect(&self, root: &StateRoot) -> StateInspection {
        StateInspection::new(
            root,
            InspectStatus::Ready,
            InspectReason::Compatible,
            vec![],
        )
    }
    fn store_reads_supported(&self) -> bool {
        true
    }
    fn register_artifact(&self, request: &RegisterRequest) -> Result<Registered, RegisterFailure> {
        self.calls.borrow_mut().push(request.clone());
        self.result.clone()
    }
}

fn item() -> ArtifactItem {
    ArtifactItem {
        artifact_id: "0f1e2d3c-4b5a-4968-8776-655443322110".into(),
        path: "/repo/out/caf\u{e9} \"q\" \\ \n \u{1F600}.txt".into(),
        kind: "report".into(),
        note: "n\u{e9}\t\u{1F600}\u{2028} \u{7f} \u{1}".into(),
        registered_at: "2026-01-10T10:04:00+00:00".into(),
        method: "verified_process_lineage".into(),
        registered: Observation {
            device: u64::MAX,
            inode: 9_223_372_036_854_775_808,
            size: 0,
            mtime_ns: i64::MIN,
        },
        plan: None,
    }
}

fn services(result: Result<Registered, RegisterFailure>) -> Services {
    Services {
        result,
        calls: RefCell::new(Vec::new()),
    }
}

fn done() -> Result<Registered, RegisterFailure> {
    Ok(Registered {
        task: TaskId::new(TASK.into()).unwrap(),
        item: item(),
    })
}

fn run(services: &Services, extra: &[&str]) -> Outcome {
    let mut argv: Vec<String> = ["register-artifact", "out/a.txt", "--kind", "report"]
        .iter()
        .map(ToString::to_string)
        .collect();
    argv.extend(extra.iter().map(ToString::to_string));
    dispatch(&argv, services)
}

const ITEM_PLAIN: &str = r#"{
  "artifact_id": "0f1e2d3c-4b5a-4968-8776-655443322110",
  "task_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
  "path": "/repo/out/caf@E9@ \"q\" \\ \n @D83D@@DE00@.txt",
  "kind": "report",
  "note": "n@E9@\t@D83D@@DE00@@U2028@ \u007f \u0001",
  "registered_at": "2026-01-10T10:04:00+00:00",
  "provenance": {
    "method": "verified_process_lineage",
    "task_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
  },
  "registered_observation": {
    "device": 18446744073709551615,
    "inode": 9223372036854775808,
    "size": 0,
    "mtime_ns": -9223372036854775808
  }
}
"#;
const ITEM_LINE: &str = r#"{"artifact_id": "0f1e2d3c-4b5a-4968-8776-655443322110", "task_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", "path": "/repo/out/caf@E9@ \"q\" \\ \n @D83D@@DE00@.txt", "kind": "report", "note": "n@E9@\t@D83D@@DE00@@U2028@ \u007f \u0001", "registered_at": "2026-01-10T10:04:00+00:00", "provenance": {"method": "verified_process_lineage", "task_id": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"}, "registered_observation": {"device": 18446744073709551615, "inode": 9223372036854775808, "size": 0, "mtime_ns": -9223372036854775808}}"#;

/// Expands the escape placeholders into the `\\uXXXX` text `json.dumps` writes.
fn escaped(template: &str) -> String {
    let unit = |hex: &str| format!("{}u{hex}", '\\');
    template
        .replace("@E9@", &unit("00e9"))
        .replace("@D83D@", &unit("d83d"))
        .replace("@DE00@", &unit("de00"))
        .replace("@U2028@", &unit("2028"))
}

fn stamped(key: &str, body: &str) -> String {
    format!(
        "{{\"v\": 1, \"{key}\": {body}, \"product\": \"harflow\", \"format\": \"harflow.ctl\", \"product_version\": \"{PRODUCT_VERSION}\"}}\n"
    )
}

#[test]
fn the_plain_result_is_indented_json_with_ascii_escapes_and_item_key_order() {
    let services = services(done());
    let out = run(&services, &[]);
    assert_eq!(
        (out.stdout, out.stderr.as_str(), out.code),
        (escaped(ITEM_PLAIN), "", 0)
    );
    assert_eq!(
        *services.calls.borrow(),
        [RegisterRequest {
            path: "out/a.txt".into(),
            kind: "report".into(),
            note: String::new()
        }]
    );
}

#[test]
fn the_json_result_is_one_line_with_default_separators_and_the_envelope_last() {
    let out = run(&services(done()), &["--json", "--note", "n"]);
    assert_eq!(out.stdout, stamped("result", &escaped(ITEM_LINE)));
    assert_eq!((out.stderr.as_str(), out.code), ("", 0));
    assert_eq!(out.stdout.matches('\n').count(), 1);
}

#[test]
fn a_duplicate_renders_the_stored_item_exactly_as_a_new_one() {
    let first = run(&services(done()), &[]);
    let again = run(&services(done()), &[]);
    assert_eq!(first.stdout, again.stdout);
}

#[test]
fn undecidable_and_artifact_refusals_are_exit_one_with_their_codes() {
    let cases = [
        (
            RegisterFailure::Undecidable("caf\u{e9} unset".into()),
            "caller_undecidable",
        ),
        (
            RegisterFailure::artifact("caf\u{e9} unset"),
            "artifact_error",
        ),
    ];
    for (failure, code) in cases {
        let plain = run(&services(Err(failure.clone())), &[]);
        assert_eq!(
            (plain.stdout.as_str(), plain.stderr.as_str(), plain.code),
            ("", "harflow-ctl: error: caf\u{e9} unset\n", 1)
        );
        let json = run(&services(Err(failure)), &["--json"]);
        let body = format!("{{\"code\": \"{code}\", \"message\": \"caf\\u00e9 unset\"}}");
        assert_eq!(json.stdout, stamped("error", &body));
        assert_eq!(
            (json.stderr.as_str(), json.code),
            ("harflow-ctl: error: caf\u{e9} unset\n", 1)
        );
    }
}

#[test]
fn an_unknown_commit_outcome_is_exit_three_and_is_not_retried() {
    let message = "Artifact registration commit outcome is unknown. Retry the identical command while the task is still running: if the item was recorded, the identical registration returns it; changed arguments or a changed file register a new item.";
    let failing = services(Err(RegisterFailure::Unknown(message.into())));
    let plain = run(&failing, &[]);
    assert_eq!(
        (plain.stdout.as_str(), plain.stderr, plain.code),
        ("", format!("harflow-ctl: error: {message}\n"), 3)
    );
    let json = run(&failing, &["--json"]);
    let document: Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(document["unknown"], json!({"message": message}));
    assert_eq!((json.stderr.as_str(), json.code), ("", 3));
    assert_eq!(
        failing.calls.borrow().len(),
        2,
        "one call per invocation, never replayed"
    );
}

#[test]
fn store_failures_use_the_managed_read_documents() {
    let busy = RegisterFailure::Read(ReadError::Store(StoreFailure::Busy));
    let plain = run(&services(Err(busy.clone())), &[]);
    assert_eq!(
        (plain.stdout.as_str(), plain.stderr.as_str(), plain.code),
        ("", "harflow-ctl: error: State is busy; retry the read\n", 1)
    );
    let json = run(&services(Err(busy)), &["--json"]);
    let document: Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(document["error"]["code"], "state_busy");
    assert_eq!(json.code, 1);
}

#[test]
fn usage_errors_exit_two_before_any_service_call() {
    let services = services(done());
    let plain = dispatch(&["register-artifact".to_owned()], &services);
    assert_eq!(
        (plain.stdout.as_str(), plain.stderr.as_str(), plain.code),
        (
            "",
            "harflow-ctl register-artifact: error: the following arguments are required: path, --kind\n",
            2
        )
    );
    let argv: Vec<String> = ["register-artifact", "--json", "p", "--kind", "bogus"]
        .iter()
        .map(ToString::to_string)
        .collect();
    let json = dispatch(&argv, &services);
    let message = "argument --kind: invalid choice: 'bogus' (choose from 'screenshot', 'log', 'report', 'other')";
    let document: Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(
        document["error"],
        json!({"code": "usage", "message": message})
    );
    assert_eq!(json.code, 2);
    assert!(services.calls.borrow().is_empty());
}

#[test]
fn a_service_without_registration_reports_it_unavailable() {
    struct Bare;
    impl CtlServices for Bare {
        fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
            Ok(StateRoot::from_normalized("/workspace/state".into()))
        }
        fn host_identity(&self) -> HostIdentity {
            HostIdentity::from_rust("macos", "aarch64")
        }
        fn inspect(&self, root: &StateRoot) -> StateInspection {
            StateInspection::new(
                root,
                InspectStatus::Ready,
                InspectReason::Compatible,
                vec![],
            )
        }
        fn store_reads_supported(&self) -> bool {
            true
        }
    }
    let argv: Vec<String> = ["register-artifact", "p", "--kind", "log"]
        .iter()
        .map(ToString::to_string)
        .collect();
    let out = dispatch(&argv, &Bare);
    assert_eq!(
        (out.stderr.as_str(), out.code),
        (
            "harflow-ctl: error: Artifact registration is unavailable on this platform.\n",
            1
        )
    );
}
