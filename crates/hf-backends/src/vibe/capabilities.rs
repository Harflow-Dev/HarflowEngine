use hf_domain::{
    backend_capabilities::{BackendCapabilities, EffortCapability, NetworkControl},
    launch_options::Freedom,
};

const EFFORT_CAVEAT: &str = "effort is config-only ([[models]].thinking, off/low/medium/high/max) with no CLI flag at all. It is not exposed here because vibe's config-layer precedence — lowest to highest: schema defaults, GrowthBook experiments, user TOML, project TOML (outranks the user's own, and --trust honours it), VIBE_* env vars, runtime overrides, agent-profile overrides (always in effect here, since --agent is always passed), enforced admin config — means an env override keyed off the user's own config could silently apply to the wrong model, or be overridden by a layer harflow_mcp cannot inspect. A faithful translation, if this is ever revisited, is low->low, medium->medium, high->high, xhigh->max — vibe's own OpenAI-responses backend maps its max to xhigh";
const NETWORK_CONTROL_CAVEAT: &str = "network=True is accepted as 'impose no barrier of our own', which this backend genuinely delivers by having none to impose — not a claim of reachability: enforcement.network_access stays not_controlled, and the surrounding environment decides. network=False is refused outright: there is no barrier this backend could raise, and a silently-ignored block would be indistinguishable from an enforced one";

pub const VIBE_CAPABILITIES: BackendCapabilities = BackendCapabilities {
    name: "vibe",
    binary: "vibe",
    tracks_background_tasks: false,
    supports_auto_continue: true,
    chooses_session_id: false,
    supports_turn_cap: true,
    reports_cost_usd: false,
    os_sandbox: false,
    per_command_deny: false,
    // Model selection and caller approvals require ACP.
    supports_model_selection: true,
    reasoning_effort: EffortCapability {
        accepts_parameter: false,
        levels: &[],
        native_flag: "",
        accepted_in_real_run: false,
        levels_change_behaviour: false,
        caveats: &[EFFORT_CAVEAT],
    },
    network_control: NetworkControl {
        can_enable: &Freedom::ALL,
        can_block: &[],
        caveats: &[NETWORK_CONTROL_CAVEAT],
    },
    supports_live_input: false,
    system_guidance: None,
    supports_caller_approvals: true,
    live_input_message_is_turn: false,
    resume_may_start_fresh: false,
};
