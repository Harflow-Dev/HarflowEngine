//! Codex launch planning for starts and resumes: argv, stdin shape, plan verification and enforcement
//! disclosure. Evidence: HarflowMCP 3ce4b9d src/harflow_mcp/backends/codex.py (launch side).
//! The stream side, system guidance, scratch directories and caller approvals are separate
//! slices; this adapter refuses everything it does not write.
mod argv;
mod capabilities;
mod enforcement;
mod stream;
mod verify;
mod walk;

pub use capabilities::CODEX_CAPABILITIES;
use hf_application::backend_launch::{BackendLaunchPlanner, LaunchRequest, PlanRefusal, network};
use hf_domain::{
    backend_capabilities::{BackendCapabilities, Enforcement},
    launch_options::{CapabilityRefusal, LaunchOptions, LaunchPlan, StdinPlan},
    text::py_is_blank,
};
pub use stream::CodexStreamPolicy;

/// The Codex planner. It holds one observation: the `sandbox_workspace_write.writable_roots` the
/// caller read from the user's Codex configuration, a partial observation and never an authority
/// (codex.py `_configured_writable_roots`). Reading that file is the host's job, so an empty value
/// means "none observed", not "no additional authority".
#[derive(Clone, Debug, Default)]
pub struct CodexLaunch {
    configured_roots: Vec<String>,
}
impl CodexLaunch {
    pub fn new(configured_roots: Vec<String>) -> Self {
        Self { configured_roots }
    }
}

/// The command line to write: a new session, or the session with this thread id.
#[derive(Clone, Copy)]
enum Shape<'a> {
    Start,
    Resume(&'a str),
}

impl CodexLaunch {
    /// Continues the session `thread`. Pass only an id that the session's first run reported: codex
    /// may accept other values as a session name.
    pub fn plan_resume(
        &self,
        request: &LaunchRequest<'_>,
        thread: &str,
    ) -> Result<LaunchPlan, PlanRefusal> {
        build(request, Shape::Resume(thread))
    }

    /// `verify` for a plan of `plan_resume` with the same thread id.
    pub fn verify_resume(
        &self,
        request: &LaunchRequest<'_>,
        thread: &str,
        plan: &LaunchPlan,
    ) -> Result<(), PlanRefusal> {
        verify::verify(request, Shape::Resume(thread), plan)
    }
}

/// codex.py `build_start_argv` and `build_resume_argv` (:638-687). Python's refusals come in this
/// order: a missing thread id (resume) or a supplied session (start), a turn cap, the effort (a closed enum here, so
/// it cannot be invalid), the network request, a blank prompt, then `assert_safe` over the finished
/// invocation.
fn build(request: &LaunchRequest<'_>, shape: Shape<'_>) -> Result<LaunchPlan, PlanRefusal> {
    verify::reject_unsupported(request, shape)?;
    let options = request.options;
    network(&CODEX_CAPABILITIES, options.freedom, options.network)
        .map_err(|_| PlanRefusal::Capability)?;
    if request.prompt.is_empty() || py_is_blank(request.prompt) {
        return Err(PlanRefusal::InvalidPrompt);
    }
    let mut args = argv::options(request.cwd, options);
    if matches!(shape, Shape::Resume(_)) {
        args.push("resume".into());
    }
    args.push("--".into());
    if let Shape::Resume(thread) = shape {
        args.push(thread.into());
    }
    let (stdin, prompt_arg) = if argv::uses_stdin(request.prompt) {
        args.push("-".into());
        (
            StdinPlan::PipeOnce(request.prompt.as_bytes().to_vec()),
            None,
        )
    } else {
        args.push(request.prompt.into());
        (StdinPlan::Null, Some(args.len() - 1))
    };
    let plan = LaunchPlan {
        args,
        stdin,
        env: Vec::new(),
        prompt_arg,
    };
    // The builder's own final seam, as in Python: what it wrote must pass the verifier.
    verify::verify(request, shape, &plan)?;
    Ok(plan)
}

impl BackendLaunchPlanner for CodexLaunch {
    fn capabilities(&self) -> &'static BackendCapabilities {
        &CODEX_CAPABILITIES
    }
    fn plan(&self, request: &LaunchRequest<'_>) -> Result<LaunchPlan, PlanRefusal> {
        build(request, Shape::Start)
    }

    fn verify(&self, request: &LaunchRequest<'_>, plan: &LaunchPlan) -> Result<(), PlanRefusal> {
        verify::verify(request, Shape::Start, plan)
    }
    fn enforcement(
        &self,
        _cwd: &str,
        options: &LaunchOptions,
    ) -> Result<Enforcement, CapabilityRefusal> {
        enforcement::enforcement(options, &self.configured_roots)
    }
}
