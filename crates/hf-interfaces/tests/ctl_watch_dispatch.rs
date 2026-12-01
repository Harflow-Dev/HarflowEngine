#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! Watch dispatch preserves the bounded operation envelope and direct-caller gate.
mod ctl_reads_support;
use ctl_reads_support::{Fake, args, fake};
use hf_application::{
    ctl::task_reads::{
        ReadError, Reads, StoreFailure, TaskSnapshotPort, WatchOpenPort, WatchSessionPort,
    },
    task_watch::{TaskWatchPort, WatchError},
};
use hf_domain::{
    ctl::{
        caller::{EnvMarkers, PidObservation},
        identity::HostIdentity,
        inspect::StateInspection,
        state_root::{InvalidStateRoot, StateRoot},
    },
    task_watch::{WatchReason, WatchRequest, WatchResult, WatchState},
};
use hf_interfaces::ctl::dispatch::{CtlServices, dispatch};
use serde_json::Value;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

struct Script {
    result: Result<WatchResult, WatchError>,
    snapshot_failure: bool,
    opened: RefCell<usize>,
    open_deadline: RefCell<Option<Instant>>,
    operation_deadline: RefCell<Option<Instant>>,
    request: RefCell<Option<WatchRequest>>,
}

impl Script {
    fn baseline() -> Self {
        Self {
            result: Ok(WatchResult {
                state: WatchState::Baseline,
                cursor: Some("opaque-cursor".into()),
                reason: None,
            }),
            snapshot_failure: false,
            opened: RefCell::new(0),
            open_deadline: RefCell::new(None),
            operation_deadline: RefCell::new(None),
            request: RefCell::new(None),
        }
    }
}

struct Session<'a> {
    base: &'a Fake,
    script: &'a Script,
}

impl TaskWatchPort for Session<'_> {
    fn execute(
        &self,
        request: &WatchRequest,
        deadline: Instant,
    ) -> Result<WatchResult, WatchError> {
        *self.script.operation_deadline.borrow_mut() = Some(deadline);
        *self.script.request.borrow_mut() = Some(request.clone());
        self.script.result.clone()
    }
}

impl WatchSessionPort for Session<'_> {
    fn with_snapshot(
        &self,
        _: Instant,
        action: &mut dyn FnMut(&dyn TaskSnapshotPort) -> Result<(), ReadError>,
    ) -> Result<(), ReadError> {
        if self.script.snapshot_failure {
            return Err(ReadError::Store(StoreFailure::Busy));
        }
        action(self.base)
    }
}

struct Opener<'a> {
    base: &'a Fake,
    script: &'a Script,
}

impl WatchOpenPort for Opener<'_> {
    fn open(
        &self,
        _: &StateRoot,
        deadline: Instant,
    ) -> Result<Option<Box<dyn WatchSessionPort + '_>>, WatchError> {
        *self.script.opened.borrow_mut() += 1;
        *self.script.open_deadline.borrow_mut() = Some(deadline);
        Ok(Some(Box::new(Session {
            base: self.base,
            script: self.script,
        })))
    }
}

struct Services {
    base: Fake,
    markers: EnvMarkers,
    script: Option<Script>,
}

impl CtlServices for Services {
    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        Ok(StateRoot::from_normalized(self.base.root.clone()))
    }

    fn host_identity(&self) -> HostIdentity {
        HostIdentity::from_rust("macos", "aarch64")
    }

    fn inspect(&self, root: &StateRoot) -> StateInspection {
        self.base.inspect(root)
    }

    fn store_reads_supported(&self) -> bool {
        true
    }

    fn reads(&self) -> Option<Reads<'_>> {
        Some(Reads {
            roots: &self.base,
            store: &self.base,
            process: &self.base,
            markers: self.markers,
            deadline: Instant::now() + Duration::from_secs(600),
        })
    }

    fn task_watch(&self, _: &StateRoot) -> Option<Box<dyn WatchOpenPort + '_>> {
        self.script.as_ref().map(|script| {
            Box::new(Opener {
                base: &self.base,
                script,
            }) as Box<dyn WatchOpenPort>
        })
    }
}

fn service(script: Option<Script>, markers: EnvMarkers) -> Services {
    Services {
        base: fake("completed", Some(0), PidObservation::Absent),
        markers,
        script,
    }
}

fn output(services: &Services, args_in: &[&str]) -> (i32, String, Value) {
    let outcome = dispatch(&args(args_in), services);
    let parsed = serde_json::from_str(&outcome.stdout).expect("JSON envelope");
    (outcome.code, outcome.stdout, parsed)
}

#[test]
fn absent_opener_uses_the_normal_json_invalid_choice_path() {
    let services = service(None, EnvMarkers::default());
    let (code, _, document) = output(&services, &["task-list-watch", "--json"]);
    assert_eq!(code, 2);
    assert_eq!(document["error"]["code"], "usage");
    assert!(
        document["error"]["message"]
            .as_str()
            .unwrap()
            .contains("invalid choice: 'task-list-watch'")
    );
}

#[test]
fn usage_envelope_uses_only_the_literal_json_token() {
    let services = service(None, EnvMarkers::default());
    let abbreviated = dispatch(
        &args(&["task-list-watch", "--wait-seconds", "31", "--j"]),
        &services,
    );
    assert_eq!(abbreviated.code, 2);
    assert!(abbreviated.stdout.is_empty());
    assert!(abbreviated.stderr.contains("0..30"));

    let after_terminator = dispatch(&args(&["task-list-watch", "--", "--json"]), &services);
    assert_eq!(after_terminator.code, 2);
    let document: Value = serde_json::from_str(&after_terminator.stdout).unwrap();
    assert_eq!(document["error"]["code"], "usage");
    assert!(
        document["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unrecognized arguments: -- --json")
    );
}

#[test]
fn an_empty_present_direct_caller_marker_refuses_before_opening() {
    let script = Script::baseline();
    let services = service(
        Some(script),
        EnvMarkers {
            present: true,
            non_empty: false,
        },
    );
    let (code, _, document) = output(&services, &["task-list-watch", "--json"]);
    assert_eq!(code, 1);
    assert_eq!(document["error"]["code"], "agent_caller");
    assert_eq!(*services.script.as_ref().unwrap().opened.borrow(), 0);
}

#[test]
fn successful_result_is_one_stamped_line_and_carries_the_expected_request() {
    let services = service(Some(Script::baseline()), EnvMarkers::default());
    let (code, stdout, document) = output(
        &services,
        &[
            "task-list-watch",
            "--cursor",
            "opaque",
            "--wait-seconds",
            "0",
            "--json",
        ],
    );
    assert_eq!(code, 0);
    assert!(stdout.ends_with('\n'));
    assert!(stdout.len() <= 16 * 1024);
    assert_eq!(stdout.matches('\n').count(), 1);
    assert_eq!(document["format"], "harflow.ctl");
    assert_eq!(document["v"], 1);
    assert_eq!(document["product"], "harflow");
    assert_eq!(document["result"]["state"], "baseline");
    assert!(document.get("command").is_none());
    let request = services
        .script
        .as_ref()
        .unwrap()
        .request
        .borrow()
        .clone()
        .unwrap();
    assert_eq!(request.cursor.as_deref(), Some("opaque"));
    assert_eq!(request.wait_seconds, 0);
}

#[test]
fn invalid_success_shape_becomes_bounded_unavailable_observation() {
    let mut script = Script::baseline();
    script.result = Ok(WatchResult {
        state: WatchState::Baseline,
        cursor: None,
        reason: None,
    });
    let services = service(Some(script), EnvMarkers::default());
    let (code, stdout, document) = output(&services, &["task-list-watch", "--json"]);
    assert_eq!(code, 0);
    assert!(stdout.len() <= 16 * 1024);
    assert_eq!(document["result"]["state"], "unavailable");
    assert!(document["result"]["cursor"].is_null());
    assert_eq!(document["result"]["reason"], "observation_unavailable");
}

#[test]
fn canonical_watch_result_shapes_keep_their_state_cursor_and_reason_fields() {
    let cursor = Some("opaque-cursor".to_owned());
    let cases = [
        (WatchState::Baseline, cursor.clone(), None, "baseline"),
        (WatchState::Changed, cursor.clone(), None, "changed"),
        (WatchState::Timeout, cursor.clone(), None, "timeout"),
        (
            WatchState::Reset,
            cursor.clone(),
            Some(WatchReason::EpochChanged),
            "reset",
        ),
        (
            WatchState::Unavailable,
            None,
            Some(WatchReason::StateMissing),
            "unavailable",
        ),
    ];
    for (state, cursor, reason, expected) in cases {
        let mut script = Script::baseline();
        script.result = Ok(WatchResult {
            state,
            cursor,
            reason,
        });
        let services = service(Some(script), EnvMarkers::default());
        let (code, _, document) = output(&services, &["task-list-watch", "--json"]);
        assert_eq!(code, 0, "{expected}");
        assert_eq!(document["result"]["state"], expected);
        if expected == "unavailable" {
            assert!(document["result"]["cursor"].is_null());
            assert_eq!(document["result"]["reason"], "state_missing");
        } else {
            assert_eq!(document["result"]["cursor"], "opaque-cursor");
            if expected == "reset" {
                assert_eq!(document["result"]["reason"], "epoch_changed");
            } else {
                assert!(document["result"].get("reason").is_none());
            }
        }
    }
}

#[test]
fn oversized_escaped_cursor_is_replaced_by_the_bounded_fallback() {
    let mut script = Script::baseline();
    let huge_cursor = "\"".repeat(9_000);
    assert!(
        huge_cursor.len() * 2 > 16 * 1024,
        "JSON escaping expands quotes"
    );
    script.result = Ok(WatchResult {
        state: WatchState::Baseline,
        cursor: Some(huge_cursor),
        reason: None,
    });
    let services = service(Some(script), EnvMarkers::default());
    let (code, stdout, document) = output(&services, &["task-list-watch", "--json"]);
    assert_eq!(code, 0);
    assert!(stdout.len() <= 16 * 1024);
    assert_eq!(document["result"]["state"], "unavailable");
    assert!(document["result"]["cursor"].is_null());
    assert_eq!(document["result"]["reason"], "observation_unavailable");
}

#[test]
fn setup_deadline_is_two_seconds_while_cursor_wait_keeps_its_longer_operation_deadline() {
    let no_cursor = service(Some(Script::baseline()), EnvMarkers::default());
    assert_eq!(
        output(
            &no_cursor,
            &["task-list-watch", "--wait-seconds", "30", "--json"]
        )
        .0,
        0
    );
    let script = no_cursor.script.as_ref().unwrap();
    let setup = script.open_deadline.borrow().unwrap();
    let operation = script.operation_deadline.borrow().unwrap();
    assert!(operation.duration_since(setup) < Duration::from_millis(100));

    let with_cursor = service(Some(Script::baseline()), EnvMarkers::default());
    assert_eq!(
        output(
            &with_cursor,
            &[
                "task-list-watch",
                "--cursor",
                "c",
                "--wait-seconds",
                "30",
                "--json"
            ]
        )
        .0,
        0
    );
    let script = with_cursor.script.as_ref().unwrap();
    let setup = script.open_deadline.borrow().unwrap();
    let operation = script.operation_deadline.borrow().unwrap();
    assert!(operation.duration_since(setup) >= Duration::from_secs(29));
    assert!(operation.duration_since(setup) <= Duration::from_secs(31));
}

#[test]
fn snapshot_store_failure_keeps_the_existing_store_error_mapping() {
    let mut script = Script::baseline();
    script.snapshot_failure = true;
    let services = service(Some(script), EnvMarkers::default());
    let (code, _, document) = output(&services, &["task-list-watch", "--json"]);
    assert_eq!(code, 1);
    assert_eq!(document["error"]["code"], "state_busy");
}

#[test]
fn invalid_cursor_uses_the_command_specific_error_code() {
    let mut script = Script::baseline();
    script.result = Err(WatchError::InvalidCursor(
        hf_application::task_watch::cursor_message::ROOT,
    ));
    let services = service(Some(script), EnvMarkers::default());
    let (code, _, document) = output(&services, &["task-list-watch", "--cursor", "bad", "--json"]);
    assert_eq!(code, 1);
    assert_eq!(document["error"]["code"], "task_list_watch_cursor_invalid");
}
