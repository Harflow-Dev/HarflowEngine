//! Backend capability and enforcement records. Evidence: HarflowMCP 3ce4b9d backends/base.py.
use crate::launch_options::{Freedom, ReasoningEffort};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EffortCapability {
    pub accepts_parameter: bool,
    pub levels: &'static [ReasoningEffort],
    pub native_flag: &'static str,
    pub accepted_in_real_run: bool,
    pub levels_change_behaviour: bool,
    pub caveats: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NetworkControl {
    pub can_enable: &'static [Freedom],
    pub can_block: &'static [Freedom],
    pub caveats: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SystemGuidance {
    FirstTurnSticky,
    PerRun,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BackendCapabilities {
    pub name: &'static str,
    pub binary: &'static str,
    pub tracks_background_tasks: bool,
    pub supports_auto_continue: bool,
    pub chooses_session_id: bool,
    pub supports_turn_cap: bool,
    pub reports_cost_usd: bool,
    pub os_sandbox: bool,
    pub per_command_deny: bool,
    pub supports_model_selection: bool,
    pub reasoning_effort: EffortCapability,
    pub network_control: NetworkControl,
    pub supports_live_input: bool,
    pub system_guidance: Option<SystemGuidance>,
    pub supports_caller_approvals: bool,
    pub live_input_message_is_turn: bool,
    pub resume_may_start_fresh: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalCommit {
    Denied,
    Allowed,
    NotEnforced,
}
impl LocalCommit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::Allowed => "allowed",
            Self::NotEnforced => "not_enforced",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Denied, Self::Allowed, Self::NotEnforced]
            .into_iter()
            .find(|v| v.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetworkAccess {
    Blocked,
    Enabled,
    Unrestricted,
    NotControlled,
}
impl NetworkAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Enabled => "enabled",
            Self::Unrestricted => "unrestricted",
            Self::NotControlled => "not_controlled",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Blocked,
            Self::Enabled,
            Self::Unrestricted,
            Self::NotControlled,
        ]
        .into_iter()
        .find(|v| v.as_str() == text)
    }
}

/// What a launch actually enforces. Caveats exclude the read-only note, which the projection adds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Enforcement {
    pub freedom: Freedom,
    pub mechanism: String,
    pub os_enforced: bool,
    pub writes_confined: bool,
    pub writable_roots: Vec<String>,
    pub commit_push_blocked: bool,
    pub direct_commit_commands_denied: bool,
    pub local_commit: LocalCommit,
    pub publish_attempts_allowed: bool,
    pub network_access: NetworkAccess,
    pub caveats: Vec<String>,
}
