//! Claude launch planning: argv, stdin shape, plan verification and enforcement disclosure.
//! Evidence: HarflowMCP 3ce4b9d src/harflow_mcp/backends/claude.py.
mod argv;
mod capabilities;
mod enforcement;
mod stream;
mod verify;

use argv::{CAPPED_POSITIONAL_MAX, LIVE_INPUT_FORMAT, common};
pub use capabilities::CLAUDE_CAPABILITIES;
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal, network},
    task_launch::LiveInputCodecPort,
};
use hf_domain::{
    backend_capabilities::{BackendCapabilities, Enforcement},
    launch_options::{CapabilityRefusal, ClaudePromptPolicy, LaunchOptions, LaunchPlan, StdinPlan},
    text::py_is_blank,
};
pub use stream::ClaudeStreamPolicy;

/// The Claude planner. Each instance owns the canonical live-input encoder it plans with.
pub struct ClaudeLaunch<'a> {
    codec: &'a dyn LiveInputCodecPort,
    policy: ClaudePromptPolicy,
}
impl<'a> ClaudeLaunch<'a> {
    pub fn new(codec: &'a dyn LiveInputCodecPort) -> Self {
        Self::with_policy(codec, ClaudePromptPolicy::RecordedMac)
    }
    pub fn with_policy(codec: &'a dyn LiveInputCodecPort, policy: ClaudePromptPolicy) -> Self {
        Self { codec, policy }
    }
}

impl BackendLaunchPlanner for ClaudeLaunch<'_> {
    fn capabilities(&self) -> &'static BackendCapabilities {
        &CLAUDE_CAPABILITIES
    }
    /// claude.py `_invocation` (:746-783). A capped run keeps a one-shot shape because
    /// `--max-turns` with live input has never been measured.
    fn plan(&self, request: &LaunchRequest<'_>) -> Result<LaunchPlan, PlanRefusal> {
        let session = request
            .session
            .ok_or(PlanRefusal::Unsafe("claude needs a chosen session id"))?;
        if request.prompt.is_empty() || py_is_blank(request.prompt) {
            return Err(PlanRefusal::InvalidPrompt);
        }
        let options = request.options;
        network(&CLAUDE_CAPABILITIES, options.freedom, options.network)
            .map_err(|_| PlanRefusal::Capability)?;
        let mut args = common(options);
        let mut prompt_arg = None;
        let stdin = match options.max_turns {
            Some(_)
                if self.policy == ClaudePromptPolicy::LinuxStdin
                    || request.prompt.len() > CAPPED_POSITIONAL_MAX =>
            {
                args.extend(["--input-format".into(), "text".into()]);
                args.extend(["--session-id".into(), session.as_str().into()]);
                StdinPlan::PipeOnce(request.prompt.as_bytes().to_vec())
            }
            Some(_) => {
                // `--` pins the boundary: the prompt is never read as an option.
                args.extend(["--session-id".into(), session.as_str().into(), "--".into()]);
                prompt_arg = Some(args.len());
                args.push(request.prompt.into());
                StdinPlan::Null
            }
            None => {
                args.extend(["--input-format".into(), LIVE_INPUT_FORMAT.into()]);
                args.extend(["--session-id".into(), session.as_str().into()]);
                StdinPlan::Live(self.live_line(request.prompt)?)
            }
        };
        Ok(LaunchPlan {
            args,
            stdin,
            env: Vec::new(),
            prompt_arg,
        })
    }
    fn verify(&self, request: &LaunchRequest<'_>, plan: &LaunchPlan) -> Result<(), PlanRefusal> {
        verify::verify(self.codec, self.policy, request, plan)
    }
    fn enforcement(
        &self,
        _cwd: &str,
        options: &LaunchOptions,
    ) -> Result<Enforcement, CapabilityRefusal> {
        enforcement::enforcement(options)
    }
}
impl ClaudeLaunch<'_> {
    fn live_line(&self, prompt: &str) -> Result<Vec<u8>, PlanRefusal> {
        let line = self
            .codec
            .encode_user_line(prompt)
            .map_err(|_| PlanRefusal::Codec)?;
        if line.is_empty()
            || line.len() > crate::backend_launch::MAX_PROMPT_BYTES * 6 + 256
            || line.last() != Some(&b'\n')
            || line[..line.len() - 1].contains(&b'\n')
            || line.contains(&0)
        {
            return Err(PlanRefusal::Codec);
        }
        Ok(line)
    }
}
