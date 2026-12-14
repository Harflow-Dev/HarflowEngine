//! Host-selected Claude child prompt transport, independent of backend discovery.
use hf_domain::launch_options::ClaudePromptPolicy;

pub const fn selected() -> ClaudePromptPolicy {
    if cfg!(target_os = "linux") {
        ClaudePromptPolicy::LinuxStdin
    } else {
        ClaudePromptPolicy::RecordedMac
    }
}
