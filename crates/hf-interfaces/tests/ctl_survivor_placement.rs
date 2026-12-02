#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Where the survivor report appears: `task.survivors` of a full status read, and
//! `result.survivors` of a cancel reply as a sibling of `cascade`.
mod ctl_reads_support;
mod survivor_support;
use ctl_reads_support::*;
use hf_application::ctl::task_control::{CancelReply, ControlFailure, ControlTarget};
use hf_domain::{
    ctl::{
        caller::PidObservation,
        identity::HostIdentity,
        inspect::{InspectReason, InspectStatus, StateInspection},
        state_root::{InvalidStateRoot, StateRoot},
    },
    ownership::Id,
    survivor::ReportingBinding,
    task_lifecycle::{CancelIntent, CancelRequest, CancelRequestOutcome, LifecycleBinding},
    task_read::TaskId,
};
use hf_interfaces::{
    ctl::dispatch::{CtlServices, Outcome, dispatch},
    survivor::project_binding,
};
use serde_json::{Value, json};
use std::{cell::RefCell, time::Instant};

const TASK: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const AT: &str = "2026-11-20T10:00:00Z";
const REPORT: fn() -> Value = || json!({"marker": "scripted report"});

fn read_binding() -> ReportingBinding {
    survivor_support::bound("running", Some(vec![1, 2, 3]))
}

fn world(status: &str, exit: Option<i64>) -> Fake {
    let mut fake = fake(status, exit, PidObservation::Present(identity(40)));
    fake.binding = Some(read_binding());
    fake.report = Some(REPORT());
    fake
}

fn status_doc(fake: &Fake, extra: &[&str]) -> Value {
    let mut list = vec!["status", ID];
    list.extend_from_slice(extra);
    let out = dispatch(&args(&list), fake);
    assert_eq!(out.code, 0, "{}", out.stderr);
    serde_json::from_str(&out.stdout).unwrap_or(Value::String(out.stdout))
}

#[test]
fn full_json_status_carries_survivors_with_the_terminal_flag_of_the_status() {
    for (status, exit, terminal) in [
        ("running", None, false),
        ("completed", Some(0), true),
        ("failed", Some(1), true),
        ("timed_out", Some(124), true),
        ("cancelled", Some(-15), true),
    ] {
        let fake = world(status, exit);
        let doc = status_doc(&fake, &["--json"]);
        assert_eq!(doc["task"]["survivors"], REPORT(), "{status}");
        assert_eq!(
            fake.projections.borrow().as_slice(),
            [(read_binding(), terminal)],
            "{status}"
        );
    }
}

#[test]
fn damaged_and_absent_bindings_reach_the_service_as_read() {
    let mut fake = world("completed", Some(0));
    fake.binding = Some(ReportingBinding::Damaged);
    status_doc(&fake, &["--json"]);
    assert_eq!(
        fake.projections.borrow().as_slice(),
        [(ReportingBinding::Damaged, true)]
    );
    // A snapshot with no binding at all never asks for a projection.
    let mut fake = world("completed", Some(0));
    fake.binding = None;
    let doc = status_doc(&fake, &["--json"]);
    assert!(doc["task"].get("survivors").is_none());
    assert!(fake.projections.borrow().is_empty());
}

#[test]
fn brief_status_neither_reads_nor_projects_survivors() {
    let fake = world("completed", Some(0));
    let doc = status_doc(&fake, &["--json", "--brief"]);
    assert!(doc["task"].get("survivors").is_none(), "{doc}");
    assert!(fake.projections.borrow().is_empty());
}

#[test]
fn text_status_never_projects_survivors() {
    let fake = world("completed", Some(0));
    let out = dispatch(&args(&["status", ID]), &fake);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(!out.stdout.contains("scripted report"));
    assert!(fake.projections.borrow().is_empty());
}

#[test]
fn a_projection_that_yields_nothing_leaves_the_status_unchanged() {
    let mut fake = world("completed", Some(0));
    fake.report = None;
    let doc = status_doc(&fake, &["--json"]);
    assert!(doc["task"].get("survivors").is_none());
    assert_eq!(fake.projections.borrow().len(), 1);
    let mut without = world("completed", Some(0));
    without.binding = None;
    assert_eq!(doc, status_doc(&without, &["--json"]));
}

struct Cancel {
    clock: Option<u64>,
    reply: Result<CancelReply, ControlFailure>,
    asked: RefCell<Vec<(ReportingBinding, bool)>>,
    report: Option<Value>,
    real: bool,
}

impl CtlServices for Cancel {
    fn survivor_report(
        &self,
        binding: &ReportingBinding,
        terminal: bool,
        _: Instant,
    ) -> Option<Value> {
        self.asked.borrow_mut().push((binding.clone(), terminal));
        if self.real {
            let leaf = survivor_support::live_leaf(100, 40);
            return project_binding(
                binding,
                terminal,
                move |_| Some(leaf.clone()),
                || self.clock,
            );
        }
        self.report.clone()
    }
    fn cancel_task(&self, _: &StateRoot, _: &str) -> Result<CancelReply, ControlFailure> {
        self.reply.clone()
    }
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

fn request() -> CancelRequest {
    let id = |value: &str| Id::new(value.repeat(32)).unwrap();
    CancelRequest {
        binding: LifecycleBinding {
            task: TaskId::new(TASK.into()).unwrap(),
            operation: id("b"),
            attempt: id("c"),
            generation: id("d"),
        },
        reason: "user_requested".into(),
        requested_at: AT.into(),
    }
}

fn reply(outcome: CancelRequestOutcome, reporting: Option<ReportingBinding>) -> CancelReply {
    CancelReply {
        target: ControlTarget {
            id: TaskId::new(TASK.into()).unwrap(),
            resolved_from: None,
            process: None,
        },
        outcome,
        observed_at: AT.into(),
        reporting,
    }
}

fn run(reply: CancelReply, report: Option<Value>, real: bool) -> (Outcome, Cancel) {
    let services = Cancel {
        clock: Some(100),
        reply: Ok(reply),
        asked: RefCell::new(Vec::new()),
        report,
        real,
    };
    let out = dispatch(&args(&["cancel", TASK, "--json"]), &services);
    (out, services)
}

fn outcomes() -> Vec<(&'static str, CancelRequestOutcome, bool)> {
    let recorded = |status: &str| CancelRequestOutcome::Recorded {
        intent: CancelIntent {
            sequence: 1,
            reason: "user_requested".into(),
            accepted_at: AT.into(),
        },
        status: status.into(),
    };
    vec![
        (
            "requested",
            CancelRequestOutcome::Requested(request()),
            false,
        ),
        (
            "already requested",
            CancelRequestOutcome::AlreadyRequested(request()),
            false,
        ),
        ("recorded", recorded("cancelled"), true),
        ("recorded, still running", recorded("running"), false),
        (
            "already terminal",
            CancelRequestOutcome::AlreadyTerminal {
                status: "failed".into(),
            },
            true,
        ),
    ]
}

#[test]
fn cancel_survivors_are_a_sibling_of_cascade_for_every_outcome() {
    for (name, outcome, terminal) in outcomes() {
        let (plain, _) = run(reply(outcome.clone(), None), None, false);
        let (out, services) = run(reply(outcome, Some(read_binding())), Some(REPORT()), false);
        assert_eq!(out.code, 0, "{name}: {}", out.stderr);
        let doc: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(doc["result"]["survivors"], REPORT(), "{name}");
        assert!(
            doc["result"]["cascade"].get("survivors").is_none(),
            "{name}"
        );
        assert_eq!(
            services.asked.borrow().as_slice(),
            [(read_binding(), terminal)],
            "{name}"
        );
        // Nothing but the sibling changed: the cascade body is the one without a report.
        let mut stripped = doc.clone();
        stripped["result"]
            .as_object_mut()
            .unwrap()
            .remove("survivors");
        assert_eq!(
            stripped,
            serde_json::from_str::<Value>(&plain.stdout).unwrap(),
            "{name}"
        );
    }
}

#[test]
fn cancel_without_a_binding_or_report_omits_survivors_and_still_succeeds() {
    for (name, outcome, _) in outcomes() {
        let (out, services) = run(reply(outcome.clone(), None), Some(REPORT()), false);
        assert_eq!(out.code, 0, "{name}");
        let doc: Value = serde_json::from_str(&out.stdout).unwrap();
        assert!(doc["result"].get("survivors").is_none(), "{name}");
        assert!(services.asked.borrow().is_empty(), "{name}");
        let (out, services) = run(reply(outcome, Some(read_binding())), None, false);
        assert_eq!(out.code, 0, "{name}");
        let doc: Value = serde_json::from_str(&out.stdout).unwrap();
        assert!(doc["result"].get("survivors").is_none(), "{name}");
        assert_eq!(services.asked.borrow().len(), 1, "{name}");
    }
}

#[test]
fn unknown_task_is_an_error_and_projects_nothing() {
    let (out, services) = run(
        reply(CancelRequestOutcome::UnknownTask, Some(read_binding())),
        Some(REPORT()),
        false,
    );
    assert_eq!(out.code, 1);
    assert!(services.asked.borrow().is_empty());
}

#[test]
fn real_projection_in_the_cancel_reply_satisfies_the_contract_placement() {
    let archive = {
        let root = survivor_support::root();
        hf_interfaces::survivor::extend_archive(
            None,
            &root,
            survivor_support::GENERATION,
            vec![survivor_support::attribution(&root, 100)],
        )
        .unwrap()
    };
    let binding = survivor_support::bound("running", Some(archive));
    for (name, outcome, _) in outcomes() {
        let (out, _) = run(reply(outcome, Some(binding.clone())), None, true);
        let doc: Value = serde_json::from_str(&out.stdout).unwrap();
        let result = &doc["result"];
        assert_eq!(
            survivor_support::checker::evaluate(&json!({"cancel_result": result})),
            Ok("present".to_owned()),
            "{name}: {result}"
        );
    }
}

#[test]
fn cancel_result_with_survivors_inside_the_cascade_is_refused_by_the_contract() {
    let (out, _) = run(
        reply(
            CancelRequestOutcome::Requested(request()),
            Some(read_binding()),
        ),
        Some(REPORT()),
        false,
    );
    let mut doc: Value = serde_json::from_str(&out.stdout).unwrap();
    let report = doc["result"]
        .as_object_mut()
        .unwrap()
        .remove("survivors")
        .unwrap();
    doc["result"]["cascade"]["survivors"] = report;
    assert_eq!(
        survivor_support::checker::evaluate(&json!({"cancel_result": doc["result"]})),
        Err("placement")
    );
}
