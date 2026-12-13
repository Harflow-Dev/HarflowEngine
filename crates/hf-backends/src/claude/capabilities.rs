//! Claude capability record. Evidence: HarflowMCP 3ce4b9d backends/claude.py:179-201, 456-487.
use hf_domain::{
    backend_capabilities::{BackendCapabilities, EffortCapability, NetworkControl, SystemGuidance},
    launch_options::{Freedom, ReasoningEffort},
};

const EFFORT_ACCEPTANCE: &str = "acceptance evidence is a real --effort xhigh run that produced no \"Unknown --effort value\" warning on stderr and completed normally; no cross-level comparison was made, so this does not show xhigh behaving differently from low";
const EFFORT_DEGRADE: &str = "an --effort value outside low/medium/high/xhigh/max is silently ignored by the CLI itself (stderr warning, default effort used, measured) — harflow_mcp's own validation is what stops an unsupported value reaching it, not the CLI";
const NETWORK_CONTROL: &str = "network=True is accepted as 'impose no barrier of our own', which this backend genuinely delivers by having none to impose — not a claim of reachability: enforcement.network_access stays not_controlled, and the surrounding environment decides. network=False is refused outright: there is no barrier this backend could raise, and a silently-ignored block would be indistinguishable from an enforced one";

pub const CLAUDE_CAPABILITIES: BackendCapabilities = BackendCapabilities {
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
        caveats: &[EFFORT_ACCEPTANCE, EFFORT_DEGRADE],
    },
    network_control: NetworkControl {
        can_enable: &Freedom::ALL,
        can_block: &[],
        caveats: &[NETWORK_CONTROL],
    },
    supports_live_input: true,
    system_guidance: Some(SystemGuidance::FirstTurnSticky),
    supports_caller_approvals: true,
    live_input_message_is_turn: false,
    resume_may_start_fresh: false,
};
