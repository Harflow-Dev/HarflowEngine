#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The survivor report through ctl with a clock behind the recorded evidence, projected for
//! real (status) or at the dispatch layer (cancel).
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
    task_lifecycle::{CancelRequest, CancelRequestOutcome, LifecycleBinding},
    task_read::TaskId,
};
use hf_interfaces::{
    ctl::dispatch::{CtlServices, dispatch},
    survivor::project_binding,
};
use serde_json::{Value, json};
use std::time::Instant;

const TASK: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn status_doc(fake: &Fake, extra: &[&str]) -> Value {
    let mut list = vec!["status", ID];
    list.extend_from_slice(extra);
    let out = dispatch(&args(&list), fake);
    assert_eq!(out.code, 0, "{}", out.stderr);
    serde_json::from_str(&out.stdout).unwrap()
}

/// A cancel service whose projection runs for real against its own clock.
struct Cancel {
    clock: Option<u64>,
    binding: ReportingBinding,
}

impl CtlServices for Cancel {
    fn survivor_report(
        &self,
        binding: &ReportingBinding,
        terminal: bool,
        _: Instant,
    ) -> Option<Value> {
        project_binding(binding, terminal, |_| None, || self.clock)
    }
    fn cancel_task(&self, _: &StateRoot, _: &str) -> Result<CancelReply, ControlFailure> {
        let id = |value: &str| Id::new(value.repeat(32)).unwrap();
        let request = CancelRequest {
            binding: LifecycleBinding {
                task: TaskId::new(TASK.into()).unwrap(),
                operation: id("b"),
                attempt: id("c"),
                generation: id("d"),
            },
            reason: "user_requested".into(),
            requested_at: "2026-11-20T10:00:00Z".into(),
        };
        Ok(CancelReply {
            target: ControlTarget {
                id: TaskId::new(TASK.into()).unwrap(),
                resolved_from: None,
                process: None,
            },
            outcome: CancelRequestOutcome::Requested(request),
            observed_at: "2026-11-20T10:00:00Z".into(),
            reporting: Some(self.binding.clone()),
        })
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

fn archive_binding() -> ReportingBinding {
    let root = survivor_support::root();
    let archive = hf_interfaces::survivor::extend_archive(
        None,
        &root,
        survivor_support::GENERATION,
        vec![survivor_support::attribution(&root, 100)],
    )
    .unwrap();
    survivor_support::bound("running", Some(archive))
}

fn reasons_of(report: &Value) -> Vec<&str> {
    report["coverage_reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect()
}

#[test]
fn status_with_a_regressed_clock_reports_evidence_unavailable_through_the_real_projection() {
    // The newest recorded observation stamp is 22 microseconds.
    for (now, terminal_status, exit, expected) in [
        (10, "running", None, vec!["evidence_unavailable"]),
        (
            10,
            "completed",
            Some(0),
            vec!["evidence_unavailable", "root_exited_unattributable"],
        ),
        (
            100,
            "running",
            None,
            vec!["refresh_incomplete", "sampling_interval"],
        ),
    ] {
        let mut world = fake(terminal_status, exit, PidObservation::Present(identity(40)));
        world.binding = Some(archive_binding());
        world.real_projection = true;
        world.now_us = now;
        let doc = status_doc(&world, &["--json"]);
        let report = &doc["task"]["survivors"];
        assert_eq!(
            reasons_of(report),
            expected,
            "clock {now} {terminal_status}"
        );
        assert_eq!(report["at"], now);
        if expected[0] == "evidence_unavailable" {
            assert_eq!(report["items"], json!([]));
            assert_eq!(report["root"]["pid"], 200, "the binding's root is kept");
        }
    }
}

#[test]
fn status_without_a_clock_omits_survivors() {
    let mut world = fake("running", None, PidObservation::Present(identity(40)));
    world.binding = Some(archive_binding());
    world.real_projection = true;
    world.clock = false;
    let doc = status_doc(&world, &["--json"]);
    assert!(doc["task"].get("survivors").is_none());
}

#[test]
fn cancel_with_a_regressed_or_missing_clock_never_invents_a_report() {
    let run_with = |clock| {
        let services = Cancel {
            clock,
            binding: archive_binding(),
        };
        let out = dispatch(&args(&["cancel", TASK, "--json"]), &services);
        assert_eq!(out.code, 0, "{}", out.stderr);
        serde_json::from_str::<Value>(&out.stdout).unwrap()
    };
    let regressed = run_with(Some(10));
    let survivors = &regressed["result"]["survivors"];
    assert_eq!(reasons_of(survivors), ["evidence_unavailable"]);
    assert_eq!(survivors["root"]["pid"], 200);
    assert_eq!(
        survivor_support::checker::evaluate(&json!({"cancel_result": regressed["result"]})),
        Ok("unknown".to_owned())
    );
    let missing = run_with(None);
    assert!(missing["result"].get("survivors").is_none());
    assert_eq!(missing["result"]["status"], "running");
}
