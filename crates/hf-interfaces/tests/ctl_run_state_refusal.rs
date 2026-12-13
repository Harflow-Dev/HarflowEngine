#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

//! The public documents of a `run` that was refused before T0: `state_incompatible` with the
//! data the reads give for the same root, `state_busy` without data, and the unchanged
//! `invalid_params` for a storage error found after classification.
use hf_application::ctl::task_run::{RunFailure, RunRequest};
use hf_domain::ctl::{
    identity::{HostIdentity, PRODUCT_VERSION},
    inspect::{InspectReason, InspectStatus, StateInspection},
    state_root::{InvalidStateRoot, StateRoot},
};
use hf_interfaces::ctl::dispatch::{CtlServices, Outcome, dispatch};
use serde_json::{Value, json};
use std::cell::RefCell;

const ROOT: &str = "/tmp/harflow-state";

struct Services {
    result: RefCell<Result<String, RunFailure>>,
}
/// The Claude capability values the ctl gate checks (the real record lives in hf-backends).
static CAPS: hf_domain::backend_capabilities::BackendCapabilities =
    hf_domain::backend_capabilities::BackendCapabilities {
        name: "claude",
        binary: "claude",
        tracks_background_tasks: true,
        supports_auto_continue: true,
        chooses_session_id: true,
        supports_turn_cap: true,
        reports_cost_usd: true,
        os_sandbox: false,
        per_command_deny: true,
        supports_model_selection: true,
        reasoning_effort: hf_domain::backend_capabilities::EffortCapability {
            accepts_parameter: true,
            levels: &hf_domain::launch_options::ReasoningEffort::ALL,
            native_flag: "--effort",
            accepted_in_real_run: true,
            levels_change_behaviour: false,
            caveats: &[],
        },
        network_control: hf_domain::backend_capabilities::NetworkControl {
            can_enable: &hf_domain::launch_options::Freedom::ALL,
            can_block: &[],
            caveats: &[],
        },
        supports_live_input: true,
        system_guidance: None,
        supports_caller_approvals: true,
        live_input_message_is_turn: false,
        resume_may_start_fresh: false,
    };

impl CtlServices for Services {
    fn backend_capabilities(
        &self,
        backend: &str,
    ) -> Option<&'static hf_domain::backend_capabilities::BackendCapabilities> {
        (backend == "claude").then_some(&CAPS)
    }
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
    fn run_task(&self, _: &StateRoot, _: &RunRequest) -> Result<String, RunFailure> {
        self.result.borrow().clone()
    }
}

fn run(result: Result<String, RunFailure>, json: bool) -> Outcome {
    let mut args: Vec<String> = [
        "run",
        "--backend",
        "claude",
        "--freedom",
        "unrestricted",
        "--repo",
        "/repo",
        "--prompt",
        "SECRET-PROMPT",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    if json {
        args.push("--json".into());
    }
    dispatch(
        &args,
        &Services {
            result: RefCell::new(result),
        },
    )
}
fn inspection(status: InspectStatus, reason: InspectReason) -> StateInspection {
    StateInspection::new(
        &StateRoot::from_normalized(ROOT.into()),
        status,
        reason,
        vec![],
    )
}
fn error_of(outcome: &Outcome) -> Value {
    assert_eq!(outcome.stdout.lines().count(), 1, "{}", outcome.stdout);
    let document: Value = serde_json::from_str(&outcome.stdout).unwrap();
    assert_eq!(document["format"], "harflow.ctl");
    assert!(document.get("result").is_none() && document.get("unknown").is_none());
    document["error"].clone()
}

/// Every reason a run can report from the classification of its root.
const REASONS: [(InspectStatus, InspectReason, &str); 8] = [
    (
        InspectStatus::Incompatible,
        InspectReason::UnmarkedNonempty,
        "unmarked_nonempty",
    ),
    (
        InspectStatus::Incompatible,
        InspectReason::InvalidMarker,
        "invalid_marker",
    ),
    (
        InspectStatus::Incompatible,
        InspectReason::ForeignStore,
        "foreign_store",
    ),
    (
        InspectStatus::Incompatible,
        InspectReason::NewerStore,
        "newer_store",
    ),
    (
        InspectStatus::Incompatible,
        InspectReason::UnsupportedLayout,
        "unsupported_layout",
    ),
    (
        InspectStatus::Incompatible,
        InspectReason::RecoveryInterrupted,
        "recovery_interrupted",
    ),
    (
        InspectStatus::Interrupted,
        InspectReason::RecoveryInterrupted,
        "recovery_interrupted",
    ),
    (
        InspectStatus::Incompatible,
        InspectReason::InfrastructureUnavailable,
        "infrastructure_unavailable",
    ),
];

#[test]
fn a_state_refusal_is_state_incompatible_with_the_data_the_reads_give() {
    for (status, reason, text) in REASONS {
        let outcome = run(Err(RunFailure::State(inspection(status, reason))), true);
        assert_eq!(outcome.code, 1, "{text}");
        let error = error_of(&outcome);
        assert_eq!(error["code"], "state_incompatible", "{text}");
        assert_eq!(error["message"], reason.message(status), "{text}");
        assert_eq!(
            error["data"],
            json!({
                "engine_version": PRODUCT_VERSION,
                "reason": text,
                "recovery_supported": false,
                "state_root": ROOT,
            }),
            "{text}"
        );
        assert_eq!(
            outcome.stderr,
            format!("harflow-ctl: error: {}\n", reason.message(status)),
            "{text}"
        );
    }
}

#[test]
fn a_state_refusal_in_text_mode_prints_only_the_message() {
    for (status, reason, text) in REASONS {
        let outcome = run(Err(RunFailure::State(inspection(status, reason))), false);
        assert_eq!(outcome.code, 1, "{text}");
        assert_eq!(outcome.stdout, "", "{text}");
        assert_eq!(
            outcome.stderr,
            format!("harflow-ctl: error: {}\n", reason.message(status)),
            "{text}"
        );
    }
}

#[test]
fn a_state_refusal_names_the_root_and_never_the_request() {
    let outcome = run(
        Err(RunFailure::State(inspection(
            InspectStatus::Incompatible,
            InspectReason::UnmarkedNonempty,
        ))),
        true,
    );
    assert!(!outcome.stdout.contains("SECRET-PROMPT") && !outcome.stderr.contains("SECRET-PROMPT"));
    assert!(outcome.stdout.contains(ROOT));
}

#[test]
fn state_busy_has_the_code_and_no_data_in_both_modes() {
    let message = "State is busy; retry the run. No launch intent was recorded.";
    let outcome = run(Err(RunFailure::Busy(message.into())), true);
    assert_eq!(outcome.code, 1);
    let error = error_of(&outcome);
    assert_eq!(error["code"], "state_busy");
    assert_eq!(error["message"], message);
    assert!(error.get("data").is_none(), "{error}");
    assert_eq!(outcome.stderr, format!("harflow-ctl: error: {message}\n"));
    let plain = run(Err(RunFailure::Busy(message.into())), false);
    assert_eq!((plain.code, plain.stdout.as_str()), (1, ""));
    assert_eq!(plain.stderr, format!("harflow-ctl: error: {message}\n"));
}

#[test]
fn a_storage_error_after_classification_stays_invalid_params() {
    let message = "State root /tmp/harflow-state changed or has participants that cannot be \
                   verified (recovery interrupted). No launch intent was recorded.";
    let outcome = run(Err(RunFailure::Refused(message.into())), true);
    assert_eq!(outcome.code, 1);
    let error = error_of(&outcome);
    assert_eq!(error["code"], "invalid_params");
    assert_eq!(error["message"], message);
    assert!(error.get("data").is_none());
}

#[test]
fn an_unknown_outcome_and_a_task_id_keep_their_documents() {
    let unknown = run(Err(RunFailure::Unknown("lost".into())), true);
    assert_eq!(unknown.code, 3);
    assert!(unknown.stdout.contains("\"unknown\""));
    let started = run(Ok("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into()), true);
    assert_eq!(started.code, 0);
    let document: Value = serde_json::from_str(&started.stdout).unwrap();
    assert_eq!(
        document["result"]["task_id"],
        "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
    );
}
