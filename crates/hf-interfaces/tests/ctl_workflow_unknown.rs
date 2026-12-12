#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! A workflow mutation whose commit outcome is unknown exits 3 with the `unknown` document,
//! and the dispatcher never asks the services a second time.
use hf_application::workflow::{catalog::DeleteResult, ctl::CtlFailure, save::SaveExpectations};
use hf_domain::{
    ctl::{
        identity::{HostIdentity, PRODUCT_VERSION},
        inspect::{InspectReason, InspectStatus, StateInspection},
        state_root::{InvalidStateRoot, StateRoot},
    },
    workflow::json::JsonObject,
};
use hf_interfaces::ctl::dispatch::{CtlServices, Outcome, dispatch};
use std::cell::Cell;

const ROOT: &str = "/tmp/harflow-state";
const MESSAGE: &str =
    "Workflow definition commit outcome is unknown. Read the definition before retrying.";

struct Services {
    failure: CtlFailure,
    calls: Cell<usize>,
}

impl CtlServices for Services {
    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        Ok(StateRoot::from_normalized(ROOT.into()))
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
    fn workflow_input(&self, _: &str) -> Result<String, String> {
        Ok(r#"{"name": "flow"}"#.to_string())
    }
    fn workflow_save(
        &self,
        _: &StateRoot,
        _: &str,
        _: &JsonObject,
        _: &SaveExpectations,
    ) -> Result<JsonObject, CtlFailure> {
        self.calls.set(self.calls.get() + 1);
        Err(self.failure.clone())
    }
    fn workflow_delete(&self, _: &StateRoot, _: &str) -> Result<DeleteResult, CtlFailure> {
        self.calls.set(self.calls.get() + 1);
        Err(self.failure.clone())
    }
}

fn run(args: &[&str], failure: CtlFailure) -> (Outcome, usize) {
    let services = Services {
        failure,
        calls: Cell::new(0),
    };
    let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
    let outcome = dispatch(&argv, &services);
    (outcome, services.calls.get())
}

const SAVE: [&str; 4] = ["workflow-save", "flow", "--definition", "-"];
const DELETE: [&str; 2] = ["workflow-delete", "flow"];

fn with_json<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut all = args.to_vec();
    all.push("--json");
    all
}

#[test]
fn an_unknown_commit_outcome_is_exit_three_with_the_unknown_document() {
    // The document is written by the ctl renderer shared with cancel, so its keys are sorted.
    for args in [&SAVE[..], &DELETE[..]] {
        let (outcome, calls) = run(&with_json(args), CtlFailure::Unknown(MESSAGE.into()));
        assert_eq!(outcome.code, 3, "{args:?}");
        assert_eq!(outcome.stderr, "", "{args:?}");
        assert_eq!(
            outcome.stdout,
            format!(
                "{{\"format\": \"harflow.ctl\", \"product\": \"harflow\", \"product_version\": \"{PRODUCT_VERSION}\", \"unknown\": {{\"message\": \"{MESSAGE}\"}}, \"v\": 1}}\n"
            ),
            "{args:?}"
        );
        assert_eq!(calls, 1, "{args:?}: the commit is never retried");
    }
}

#[test]
fn an_unknown_commit_outcome_without_json_is_a_message_on_standard_error() {
    for args in [&SAVE[..], &DELETE[..]] {
        let (outcome, calls) = run(args, CtlFailure::Unknown(MESSAGE.into()));
        assert_eq!(outcome.code, 3, "{args:?}");
        assert_eq!(outcome.stdout, "", "{args:?}");
        assert_eq!(outcome.stderr, format!("harflow-ctl: error: {MESSAGE}\n"));
        assert_eq!(calls, 1);
    }
}

#[test]
fn a_known_refusal_is_exit_one_not_exit_three() {
    let (outcome, calls) = run(&with_json(&DELETE), CtlFailure::Refused("no".into()));
    assert_eq!(outcome.code, 1);
    assert!(outcome.stdout.contains("\"error\""), "{}", outcome.stdout);
    assert!(!outcome.stdout.contains("\"unknown\""));
    assert_eq!(calls, 1);
}
