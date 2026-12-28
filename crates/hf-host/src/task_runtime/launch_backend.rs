use hf_application::backend_launch::BackendLaunchPlanner;
use hf_backends::{
    backend_launch::{CLAUDE_VERSION, CODEX_VERSION},
    claude::ClaudeLaunch,
    codex::CodexLaunch,
};
use hf_domain::launch_options::LaunchBackend;
use hf_platform::backend_launch::BackendProgram;

pub(super) fn program(backend: LaunchBackend) -> BackendProgram {
    match backend {
        LaunchBackend::Claude(_) => BackendProgram::Claude,
        LaunchBackend::Codex => BackendProgram::Codex,
    }
}

pub(super) fn version(backend: LaunchBackend) -> &'static str {
    match backend {
        LaunchBackend::Claude(_) => CLAUDE_VERSION,
        LaunchBackend::Codex => CODEX_VERSION,
    }
}

pub(super) fn planner(backend: LaunchBackend, roots: Vec<String>) -> Box<dyn BackendLaunchPlanner> {
    match backend {
        LaunchBackend::Claude(policy) => Box::new(ClaudeLaunch::with_policy(
            &super::binding::LiveCodec,
            policy,
        )),
        LaunchBackend::Codex => Box::new(CodexLaunch::new(roots)),
    }
}

pub(super) fn stream_policy(
    backend: LaunchBackend,
) -> &'static dyn hf_application::backend_stream::BackendStreamPolicy {
    match backend {
        LaunchBackend::Claude(_) => &hf_backends::claude::ClaudeStreamPolicy,
        LaunchBackend::Codex => &hf_backends::codex::CodexStreamPolicy,
    }
}
