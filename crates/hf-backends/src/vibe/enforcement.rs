use super::VIBE_CAPABILITIES;
use hf_application::backend_launch::network;
use hf_domain::{
    backend_capabilities::{Enforcement, LocalCommit, NetworkAccess},
    launch_options::{CapabilityRefusal, Freedom, LaunchOptions},
};

const NO_SANDBOX_CAVEAT: &str = "no OS sandbox: os_sandbox=False at every freedom, and nothing here confines writes to repo_path, which is only the working directory";
const ASK_CAVEAT: &str = "read_only is --agent ask: an approval policy, not a read-only write-tool exclusion. Programmatic approval requests are auto-denied, but inherited user/project policies or a custom ask profile can pre-approve writes, including bash commands and edit tools";
const ACCEPT_EDITS_CAVEAT: &str = "write_in_repo is --agent accept-edits: write_file and edit are auto-approved, but nothing confines them to repo_path, and bash is governed by the user's own [tools.bash] config just as in ask mode";
const AUTO_APPROVE_CAVEAT: &str = "unrestricted is --agent auto-approve, which sets bypass_tool_permissions: True — every approval callback that programmatic mode would otherwise auto-deny is skipped instead";
const PUBLISH_COLLAPSE_CAVEAT: &str = "identical mechanism to unrestricted: --agent auto-approve is the only agent profile that can publish here (measured: accept-edits left a git commit auto-denied, no commit landed), so publish is not narrower than unrestricted on vibe — assert_safe cannot tell these two freedoms apart from argv alone, and that collapse is deliberate";

pub(super) fn agent(freedom: Freedom) -> &'static str {
    match freedom {
        Freedom::ReadOnly => "ask",
        Freedom::WriteInRepo => "accept-edits",
        Freedom::Publish | Freedom::Unrestricted => "auto-approve",
    }
}

pub(super) fn enforcement(options: &LaunchOptions) -> Result<Enforcement, CapabilityRefusal> {
    let freedom = options.freedom;
    network(&VIBE_CAPABILITIES, freedom, options.network)?;
    let mode_caveats: &[&str] = match freedom {
        Freedom::ReadOnly => &[ASK_CAVEAT],
        Freedom::WriteInRepo => &[ACCEPT_EDITS_CAVEAT],
        Freedom::Publish => &[AUTO_APPROVE_CAVEAT, PUBLISH_COLLAPSE_CAVEAT],
        Freedom::Unrestricted => &[AUTO_APPROVE_CAVEAT],
    };
    Ok(Enforcement {
        freedom,
        mechanism: format!("vibe --agent {}", agent(freedom)),
        os_enforced: false,
        writes_confined: false,
        writable_roots: Vec::new(),
        commit_push_blocked: false,
        direct_commit_commands_denied: false,
        local_commit: LocalCommit::NotEnforced,
        publish_attempts_allowed: matches!(freedom, Freedom::Publish | Freedom::Unrestricted),
        network_access: NetworkAccess::NotControlled,
        caveats: std::iter::once(NO_SANDBOX_CAVEAT)
            .chain(mode_caveats.iter().copied())
            .map(str::to_owned)
            .collect(),
    })
}
