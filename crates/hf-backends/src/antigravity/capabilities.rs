//! Evidence: HarflowMCP 3ce4b9d backends/antigravity.py.
use hf_domain::{
    backend_capabilities::{BackendCapabilities, EffortCapability, NetworkControl},
    launch_options::{Freedom, ReasoningEffort},
};

const EFFORT_CAVEATS: &[&str] = &[
    "measured on the default model only: three paired runs gave 'low' 0/70/0 and 'high' 145/134/138 thinking tokens — non-overlapping, so the levels change behaviour there",
    "agy 1.2.14 refused `xhigh` before a model call (exit 1, `invalid --effort \"xhigh\"`). agy 1.6.4 lists it in help; acceptance was not measured, so xhigh stays outside this backend's vocabulary",
    "--effort is refused at startup (exit 1) for a model id that encodes its own level (e.g. gemini-3.8-flash-low conflicts with --effort) and for claude-sonnet-4-6 (--effort is not supported for model) — harflow_mcp cannot know which model ids take it, so a dispatch combining --model with --effort can still die at startup; base family names (gemini-3.8-flash, gemini-3.1-pro) accept it",
];
const NETWORK_CONTROL_CAVEAT: &str = "network=True is accepted as 'impose no barrier of our own', which this backend genuinely delivers by having none to impose — not a claim of reachability: enforcement.network_access stays not_controlled, and the surrounding environment decides. network=False is refused outright: there is no barrier this backend could raise, and a silently-ignored block would be indistinguishable from an enforced one";
pub const ANTIGRAVITY_CAPABILITIES: BackendCapabilities = BackendCapabilities {
    name: "antigravity",
    binary: "agy",
    tracks_background_tasks: false,
    supports_auto_continue: false,
    chooses_session_id: false,
    supports_turn_cap: false,
    reports_cost_usd: false,
    os_sandbox: false,
    per_command_deny: false,
    supports_model_selection: true,
    reasoning_effort: EffortCapability {
        accepts_parameter: true,
        levels: &[
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
        ],
        native_flag: "--effort",
        accepted_in_real_run: true,
        levels_change_behaviour: true,
        caveats: EFFORT_CAVEATS,
    },
    network_control: NetworkControl {
        can_enable: &Freedom::ALL,
        can_block: &[],
        caveats: &[NETWORK_CONTROL_CAVEAT],
    },
    supports_live_input: true,
    system_guidance: None,
    supports_caller_approvals: false,
    live_input_message_is_turn: true,
    resume_may_start_fresh: true,
};
