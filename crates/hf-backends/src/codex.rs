//! Codex launch planning for fresh starts: argv, stdin shape, plan verification and enforcement
//! disclosure. Evidence: HarflowMCP 3ce4b9d src/harflow_mcp/backends/codex.py (launch side).
//! Resume, the stream side, system guidance, scratch directories and caller approvals are separate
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

impl BackendLaunchPlanner for CodexLaunch {
    fn capabilities(&self) -> &'static BackendCapabilities {
        &CODEX_CAPABILITIES
    }
    /// codex.py `build_start_argv` (:638-654). Python's refusals come in this order: a supplied
    /// session, a turn cap, the effort (a closed enum here, so it cannot be invalid), the network
    /// request, a blank prompt, then `assert_safe` over the finished invocation.
    fn plan(&self, request: &LaunchRequest<'_>) -> Result<LaunchPlan, PlanRefusal> {
        verify::reject_unsupported(request)?;
        let options = request.options;
        network(&CODEX_CAPABILITIES, options.freedom, options.network)
            .map_err(|_| PlanRefusal::Capability)?;
        if request.prompt.is_empty() || py_is_blank(request.prompt) {
            return Err(PlanRefusal::InvalidPrompt);
        }
        let mut args = argv::options(request.cwd, options);
        args.push("--".into());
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
        verify::verify(request, &plan)?;
        Ok(plan)
    }
    fn verify(&self, request: &LaunchRequest<'_>, plan: &LaunchPlan) -> Result<(), PlanRefusal> {
        verify::verify(request, plan)
    }
    fn enforcement(
        &self,
        _cwd: &str,
        options: &LaunchOptions,
    ) -> Result<Enforcement, CapabilityRefusal> {
        enforcement::enforcement(options, &self.configured_roots)
    }
}
