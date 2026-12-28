//! Normal backend preparation, distinct from closed offline/qualification routes.
// Evidence: HarflowMCP b475c408fe9feb84409cf147550d1436030789d5,
// src/harflow_mcp/backends/claude.py::_common/_invocation/encode_live_message.
// docs/backend-cli-facts.md records live JSONL input and bypassPermissions
// independently; conformance/claude_fake/recordings pins CLI 2.1.322. This
// composition is the canonical Python production shape, not a claim that the
// exact unrestricted/live combination has a new real-provider qualification.
use crate::claude::ClaudeLaunch;
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal},
    task_launch::{BackendDiscoveryPort, BackendPreparationPort, LiveInputCodecPort},
};
use hf_domain::{
    launch_options::{ClaudePromptPolicy, StdinPlan},
    task_launch::*,
    text::py_is_blank,
};
use std::time::Instant;

// Recorded CLI version, not an executable hash or test-backend selector.
pub const CLAUDE_VERSION: &str = "2.1.322";
pub const CODEX_VERSION: &str = "0.179.0";
pub const MAX_PROMPT_BYTES: usize = 1_048_576;

pub struct ClaudePreparation<D, C> {
    discovery: D,
    codec: C,
    policy: ClaudePromptPolicy,
}
impl<D, C> ClaudePreparation<D, C> {
    pub fn new(discovery: D, codec: C) -> Self {
        Self::with_policy(discovery, codec, ClaudePromptPolicy::RecordedMac)
    }
    pub fn with_policy(discovery: D, codec: C, policy: ClaudePromptPolicy) -> Self {
        Self {
            discovery,
            codec,
            policy,
        }
    }
    pub fn discovery(&mut self) -> &mut D {
        &mut self.discovery
    }
}
impl<D: BackendDiscoveryPort, C: LiveInputCodecPort> BackendPreparationPort
    for ClaudePreparation<D, C>
{
    fn prepare(
        &mut self,
        spec: &LaunchSpec,
        deadline: Instant,
    ) -> Result<PreparedInvocation, LaunchRefusal> {
        prepare_claude_with_policy(
            spec,
            &mut self.discovery,
            &self.codec,
            self.policy,
            deadline,
        )
    }
}
pub fn validate_spec(spec: &LaunchSpec) -> Result<(), LaunchRefusal> {
    if py_is_blank(&spec.prompt)
        || spec.prompt.len() > MAX_PROMPT_BYTES
        || spec.prompt.contains('\0')
    {
        return Err(LaunchRefusal::InvalidPrompt);
    }
    if !valid_path(&spec.cwd) {
        return Err(LaunchRefusal::InvalidDirectory);
    }
    Ok(())
}
fn refusal(error: PlanRefusal) -> LaunchRefusal {
    match error {
        PlanRefusal::Capability => LaunchRefusal::UnsupportedOption,
        PlanRefusal::InvalidPrompt => LaunchRefusal::InvalidPrompt,
        PlanRefusal::Codec => LaunchRefusal::Codec,
        PlanRefusal::Unsafe(_) => LaunchRefusal::UnsafeInvocation,
    }
}
pub fn prepare_claude(
    spec: &LaunchSpec,
    discovery: &mut impl BackendDiscoveryPort,
    codec: &impl LiveInputCodecPort,
    deadline: Instant,
) -> Result<PreparedInvocation, LaunchRefusal> {
    prepare_claude_with_policy(
        spec,
        discovery,
        codec,
        ClaudePromptPolicy::RecordedMac,
        deadline,
    )
}
pub fn prepare_claude_with_policy(
    spec: &LaunchSpec,
    discovery: &mut impl BackendDiscoveryPort,
    codec: &impl LiveInputCodecPort,
    policy: ClaudePromptPolicy,
    deadline: Instant,
) -> Result<PreparedInvocation, LaunchRefusal> {
    prepare(
        spec,
        discovery,
        &ClaudeLaunch::with_policy(codec, policy),
        CLAUDE_VERSION,
        "claude",
        deadline,
    )
}
pub fn prepare(
    spec: &LaunchSpec,
    discovery: &mut impl BackendDiscoveryPort,
    planner: &(impl BackendLaunchPlanner + ?Sized),
    expected_version: &str,
    program: &str,
    deadline: Instant,
) -> Result<PreparedInvocation, LaunchRefusal> {
    validate_spec(spec)?;
    if Instant::now() >= deadline {
        return Err(LaunchRefusal::Deadline);
    }
    let request = LaunchRequest {
        session: spec.session_id.as_ref(),
        prompt: &spec.prompt,
        cwd: &spec.cwd,
        options: &spec.launch,
    };
    let plan = planner.plan(&request).map_err(refusal)?;
    planner.verify(&request, &plan).map_err(refusal)?;
    let executable = discovery.discover(deadline)?;
    validate_discovery(&executable, expected_version, program)?;
    if Instant::now() >= deadline {
        return Err(LaunchRefusal::Deadline);
    }
    let (stdin, initial_input) = match plan.stdin {
        StdinPlan::Live(bytes) => (PreparedStdin::LivePipe, bytes),
        StdinPlan::PipeOnce(bytes) => (PreparedStdin::PipeOnce, bytes),
        StdinPlan::Null => (PreparedStdin::Null, Vec::new()),
    };
    Ok(PreparedInvocation {
        session_id: spec.session_id.clone(),
        executable,
        args: plan.args,
        initial_input,
        cwd: spec.cwd.clone(),
        stdin,
    })
}
fn validate_discovery(
    value: &DiscoveredBackend,
    expected_version: &str,
    program: &str,
) -> Result<(), LaunchRefusal> {
    let binary = &value.binary;
    if !valid_path(&binary.logical_path)
        || !valid_path(&binary.physical_path)
        || binary.metadata.identity.inode == 0
        || binary.metadata.length == 0
        || binary.logical_path.rsplit('/').next() != Some(program)
    {
        return Err(LaunchRefusal::InvalidDiscovery);
    }
    if value.version != expected_version {
        return Err(LaunchRefusal::UnsupportedVersion);
    }
    Ok(())
}
fn valid_path(value: &str) -> bool {
    value.starts_with('/')
        && value.len() <= 4096
        && !value.chars().any(char::is_control)
        && !value.split('/').any(|part| part == "." || part == "..")
}
