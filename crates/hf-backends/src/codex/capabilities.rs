//! Codex capability record. Evidence: HarflowMCP 3ce4b9d backends/codex.py:123-135, 305-336.
use hf_domain::{
    backend_capabilities::{BackendCapabilities, EffortCapability, NetworkControl, SystemGuidance},
    launch_options::{Freedom, ReasoningEffort},
};

const EFFORT_CAVEAT: &str = "codex does not validate model_reasoning_effort itself — an unsupported value would reach the API as a mid-run 400 rather than being rejected up front — but that gap is moot for the fixed EFFORTS vocabulary, which every model accepts (measured: a run at 'ultra', outside this vocabulary, still recorded reasoning_effort in its session rollout end to end)";
const EFFORT_NO_COMPARISON: &str = "acceptance evidence is the run's own session rollout recording the requested model_reasoning_effort verbatim — stronger than nothing, but reasoning_output_tokens is reported as 0 at both 'low' and 'xhigh' (measured), so a cross-level behavioural comparison is not available from codex's stream at all";
const NETWORK_CONTROL: &str = "support is non-rectangular on purpose: read-only cannot enable (the sandbox_workspace_write.network_access key is inert under the read-only sandbox, measured — set true, curl still could not resolve the host) and unrestricted cannot block (danger-full-access disables the sandbox entirely, so no barrier remains to raise). Either direction is a claim about harflow_mcp's own -c override only, never about reachability — the surrounding network can still defeat it. Inherited allow rules can bypass disable pins, so effective barrier reporting remains conservative";

/// `os_sandbox: true` is faithful to Python (a sandbox mechanism exists) and does not contradict
/// `Enforcement::os_enforced: false`: a launch only requests the sandbox (see `enforcement`).
pub const CODEX_CAPABILITIES: BackendCapabilities = BackendCapabilities {
    name: "codex",
    binary: "codex",
    tracks_background_tasks: false,
    supports_auto_continue: false,
    chooses_session_id: false,
    supports_turn_cap: false,
    reports_cost_usd: false,
    os_sandbox: true,
    per_command_deny: false,
    supports_model_selection: true,
    reasoning_effort: EffortCapability {
        accepts_parameter: true,
        levels: &ReasoningEffort::ALL,
        native_flag: "-c model_reasoning_effort",
        accepted_in_real_run: true,
        levels_change_behaviour: false,
        caveats: &[EFFORT_CAVEAT, EFFORT_NO_COMPARISON],
    },
    // Non-rectangular on purpose: read-only cannot enable, unrestricted cannot block.
    network_control: NetworkControl {
        can_enable: &[
            Freedom::WriteInRepo,
            Freedom::Publish,
            Freedom::Unrestricted,
        ],
        can_block: &[Freedom::ReadOnly, Freedom::WriteInRepo, Freedom::Publish],
        caveats: &[NETWORK_CONTROL],
    },
    supports_live_input: false,
    system_guidance: Some(SystemGuidance::FirstTurnSticky),
    // Python's value. Caller approvals run through the app-server shape, which this adapter never
    // writes, so `verify` refuses an exec argv carrying them and `run` keeps refusing the option.
    supports_caller_approvals: true,
    live_input_message_is_turn: false,
    resume_may_start_fresh: false,
};
