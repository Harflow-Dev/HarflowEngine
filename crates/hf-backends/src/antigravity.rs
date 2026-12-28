//! Evidence: HarflowMCP 3ce4b9d backends/antigravity.py.
mod capabilities;
mod enforcement;
mod stream;
mod verify;

pub use capabilities::ANTIGRAVITY_CAPABILITIES;
use hf_application::{
    backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal, network},
    task_launch::LiveInputCodecPort,
};
use hf_domain::{
    backend_capabilities::{BackendCapabilities, Enforcement},
    launch_options::{CapabilityRefusal, LaunchOptions, LaunchPlan, StdinPlan},
    text::py_is_blank,
};
pub use stream::AntigravityStreamPolicy;

pub struct AntigravityLaunch<'a> {
    codec: &'a dyn LiveInputCodecPort,
}

impl<'a> AntigravityLaunch<'a> {
    pub fn new(codec: &'a dyn LiveInputCodecPort) -> Self {
        Self { codec }
    }

    pub fn plan_resume(
        &self,
        request: &LaunchRequest<'_>,
        id: &str,
    ) -> Result<LaunchPlan, PlanRefusal> {
        self.build(request, Some(id))
    }

    pub fn verify_resume(
        &self,
        request: &LaunchRequest<'_>,
        id: &str,
        plan: &LaunchPlan,
    ) -> Result<(), PlanRefusal> {
        verify::verify(self, request, Some(id), plan)
    }

    fn build(
        &self,
        request: &LaunchRequest<'_>,
        resume: Option<&str>,
    ) -> Result<LaunchPlan, PlanRefusal> {
        if request.session.is_some() {
            return Err(PlanRefusal::Unsafe(
                "antigravity mints its own conversation id",
            ));
        }
        if resume == Some("") {
            return Err(PlanRefusal::Unsafe(
                "resuming antigravity needs the conversation id its first run reported",
            ));
        }
        let options = request.options;
        if options.max_turns.is_some() {
            return Err(PlanRefusal::Capability);
        }
        if py_is_blank(request.prompt) {
            return Err(PlanRefusal::InvalidPrompt);
        }
        if options.reasoning_effort.is_some_and(|effort| {
            !ANTIGRAVITY_CAPABILITIES
                .reasoning_effort
                .levels
                .contains(&effort)
        }) {
            return Err(PlanRefusal::Capability);
        }
        network(&ANTIGRAVITY_CAPABILITIES, options.freedom, options.network)
            .map_err(|_| PlanRefusal::Capability)?;
        let model = options.model.as_deref().filter(|model| !model.is_empty());
        verify::check_values(request.cwd, model, resume)?;

        let mut args = [
            "--output-format",
            "stream-json",
            "--input-format",
            "stream-json",
            "--add-dir",
            request.cwd,
        ]
        .map(str::to_owned)
        .to_vec();
        if let Some(mode) = enforcement::mode(options.freedom) {
            args.extend(["--mode".into(), mode.into()]);
        } else {
            args.push("--dangerously-skip-permissions".into());
        }
        if let Some(model) = model {
            args.extend(["--model".into(), model.into()]);
        }
        if let Some(effort) = options.reasoning_effort {
            args.extend(["--effort".into(), effort.as_str().into()]);
        }
        if let Some(id) = resume {
            args.extend(["--conversation".into(), id.into()]);
        }
        Ok(LaunchPlan {
            args,
            stdin: StdinPlan::Live(self.live_line(request.prompt)?),
            env: Vec::new(),
            prompt_arg: None,
        })
    }

    fn live_line(&self, prompt: &str) -> Result<Vec<u8>, PlanRefusal> {
        let line = self
            .codec
            .encode_user_line(prompt)
            .map_err(|_| PlanRefusal::Codec)?;
        let Some(body) = line.strip_suffix(b"\n") else {
            return Err(PlanRefusal::Codec);
        };
        if body.is_empty()
            || body.contains(&b'\n')
            || body.contains(&0)
            || line.len() > crate::backend_launch::MAX_PROMPT_BYTES * 6 + 256
        {
            return Err(PlanRefusal::Codec);
        }
        Ok(line)
    }
}

impl BackendLaunchPlanner for AntigravityLaunch<'_> {
    fn capabilities(&self) -> &'static BackendCapabilities {
        &ANTIGRAVITY_CAPABILITIES
    }

    fn plan(&self, request: &LaunchRequest<'_>) -> Result<LaunchPlan, PlanRefusal> {
        self.build(request, None)
    }

    fn verify(&self, request: &LaunchRequest<'_>, plan: &LaunchPlan) -> Result<(), PlanRefusal> {
        verify::verify(self, request, None, plan)
    }

    fn enforcement(
        &self,
        _cwd: &str,
        options: &LaunchOptions,
    ) -> Result<Enforcement, CapabilityRefusal> {
        enforcement::enforcement(options)
    }
}
