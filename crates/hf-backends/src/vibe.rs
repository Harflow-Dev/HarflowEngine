//! Vibe launch planning, verification and enforcement disclosure.
//! Evidence: HarflowMCP 3ce4b9d src/harflow_mcp/backends/vibe.py (launch side).
mod capabilities;
mod enforcement;
mod stream;
mod verify;

pub use capabilities::VIBE_CAPABILITIES;
use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal, network};
use hf_domain::{
    backend_capabilities::{BackendCapabilities, Enforcement},
    launch_options::{CapabilityRefusal, LaunchOptions, LaunchPlan, StdinPlan},
    text::{py_is_blank, py_is_whitespace},
};
pub use stream::VibeStreamPolicy;

const ARGV_PROMPT_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, Default)]
pub struct VibeLaunch;

impl VibeLaunch {
    pub fn plan_resume(
        &self,
        request: &LaunchRequest<'_>,
        id: &str,
    ) -> Result<LaunchPlan, PlanRefusal> {
        build(request, Some(id))
    }

    pub fn verify_resume(
        &self,
        request: &LaunchRequest<'_>,
        id: &str,
        plan: &LaunchPlan,
    ) -> Result<(), PlanRefusal> {
        verify::verify(request, Some(id), plan)
    }
}

impl BackendLaunchPlanner for VibeLaunch {
    fn capabilities(&self) -> &'static BackendCapabilities {
        &VIBE_CAPABILITIES
    }

    fn plan(&self, request: &LaunchRequest<'_>) -> Result<LaunchPlan, PlanRefusal> {
        build(request, None)
    }

    fn verify(&self, request: &LaunchRequest<'_>, plan: &LaunchPlan) -> Result<(), PlanRefusal> {
        verify::verify(request, None, plan)
    }

    fn enforcement(
        &self,
        _cwd: &str,
        options: &LaunchOptions,
    ) -> Result<Enforcement, CapabilityRefusal> {
        enforcement::enforcement(options)
    }
}

fn build(request: &LaunchRequest<'_>, resume: Option<&str>) -> Result<LaunchPlan, PlanRefusal> {
    if resume == Some("") {
        return Err(PlanRefusal::Unsafe(
            "resuming vibe needs the session id its first run reported",
        ));
    }
    if request.session.is_some() {
        return Err(PlanRefusal::Unsafe("vibe mints its own session id"));
    }
    let options = request.options;
    if options.reasoning_effort.is_some() {
        return Err(PlanRefusal::Capability);
    }
    network(&VIBE_CAPABILITIES, options.freedom, options.network)
        .map_err(|_| PlanRefusal::Capability)?;
    let prompt = request.prompt;
    if py_is_blank(prompt) {
        return Err(PlanRefusal::InvalidPrompt);
    }
    let piped = prompt.len() > ARGV_PROMPT_BYTES;
    if piped && prompt.trim_matches(py_is_whitespace) != prompt {
        return Err(PlanRefusal::Unsafe(
            "vibe trims outer whitespace from a piped prompt",
        ));
    }
    if options.model.is_some() {
        return Err(PlanRefusal::Capability);
    }
    verify::check_values(request.cwd, resume)?;

    let mut args = [
        "--output",
        "streaming",
        "--trust",
        "--agent",
        enforcement::agent(options.freedom),
        "--workdir",
        request.cwd,
    ]
    .map(str::to_owned)
    .to_vec();
    if let Some(cap) = options.max_turns {
        args.extend(["--max-turns".into(), cap.as_decimal()]);
    }
    if let Some(id) = resume {
        args.extend(["--resume".into(), id.into()]);
    }
    let (stdin, prompt_arg) = if piped {
        args.push("--prompt=".into());
        (StdinPlan::PipeOnce(prompt.as_bytes().to_vec()), None)
    } else {
        args.push(format!("--prompt={prompt}"));
        (StdinPlan::Null, Some(args.len() - 1))
    };
    Ok(LaunchPlan {
        args,
        stdin,
        env: vec![("VIBE_CLI".into(), "python".into())],
        prompt_arg,
    })
}
