//! A recording `CtlServices` for the run gate and option tests.
#![allow(dead_code)]
use hf_application::ctl::task_run::{RunFailure, RunRequest};
use hf_domain::{
    backend_capabilities::{BackendCapabilities, EffortCapability, NetworkControl},
    ctl::{
        identity::HostIdentity,
        inspect::{InspectReason, InspectStatus, StateInspection},
        state_root::{InvalidStateRoot, StateRoot},
    },
    launch_options::{Freedom, ReasoningEffort},
};
use hf_interfaces::ctl::dispatch::{CtlServices, Outcome, dispatch};
use std::cell::{Cell, RefCell};

pub const TASK: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

/// The Claude capability values the ctl gate checks (the real record lives in hf-backends).
pub static CAPS: BackendCapabilities = BackendCapabilities {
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
    reasoning_effort: EffortCapability {
        accepts_parameter: true,
        levels: &ReasoningEffort::ALL,
        native_flag: "--effort",
        accepted_in_real_run: true,
        levels_change_behaviour: false,
        caveats: &[],
    },
    network_control: NetworkControl {
        can_enable: &Freedom::ALL,
        can_block: &[],
        caveats: &[],
    },
    supports_live_input: true,
    system_guidance: None,
    supports_caller_approvals: true,
    live_input_message_is_turn: false,
    resume_may_start_fresh: false,
};

pub struct Services {
    pub known: bool,
    pub root_calls: Cell<usize>,
    pub run_calls: Cell<usize>,
    pub root_ok: bool,
    pub request: RefCell<Option<RunRequest>>,
}
impl Services {
    pub fn new() -> Self {
        Self {
            known: true,
            root_calls: Cell::new(0),
            run_calls: Cell::new(0),
            root_ok: true,
            request: RefCell::new(None),
        }
    }
}
impl CtlServices for Services {
    fn backend_capabilities(&self, backend: &str) -> Option<&'static BackendCapabilities> {
        (self.known && backend == "claude").then_some(&CAPS)
    }
    fn resolve_state_root(&self) -> Result<StateRoot, InvalidStateRoot> {
        self.root_calls.set(self.root_calls.get() + 1);
        if self.root_ok {
            Ok(StateRoot::from_normalized("/tmp/harflow-state".into()))
        } else {
            Err(InvalidStateRoot {
                message: "bad root",
            })
        }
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
    fn run_task(&self, _: &StateRoot, request: &RunRequest) -> Result<String, RunFailure> {
        self.run_calls.set(self.run_calls.get() + 1);
        *self.request.borrow_mut() = Some(request.clone());
        Ok(TASK.into())
    }
}

pub fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| (*p).to_owned()).collect()
}
/// `run --backend claude --repo /repo --prompt <prompt>` followed by `extra`.
pub fn run_args(prompt: &str, extra: &[&str]) -> Vec<String> {
    let mut all = args(&[
        "run",
        "--backend",
        "claude",
        "--repo",
        "/repo",
        "--prompt",
        prompt,
    ]);
    all.extend(extra.iter().map(|e| (*e).to_owned()));
    all
}
pub fn run(services: &Services, argv: &[String]) -> Outcome {
    dispatch(argv, services)
}
