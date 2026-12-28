//! Evidence: HarflowMCP 3ce4b9d backends/antigravity.py.
use super::ANTIGRAVITY_CAPABILITIES;
use hf_application::backend_launch::network;
use hf_domain::{
    backend_capabilities::{Enforcement, LocalCommit, NetworkAccess},
    launch_options::{CapabilityRefusal, Freedom, LaunchOptions},
};

const NO_SANDBOX_CAVEAT: &str = "no OS sandbox: the agent can read and write outside repo_path, which is only its working directory";
const SETTINGS_CAVEAT: &str = "all of this is agy's own permission layer plus the user's settings.json allow-rules, which can widen it — nothing here is OS-enforced";
const SANDBOX_UNUSED_CAVEAT: &str = "--sandbox is deliberately unused: it is OS-level but only for commands, and measured not usable for real work (commands could not write inside the repo nor read ~/.gitconfig, yet curl reached the network and the file-writing tool wrote outside the repo; measured from inside a nested sandbox, so the in-repo denial may partly reflect that)";
const HEADLESS_DENIAL_CAVEAT: &str = "a headless denial ends the run as status SUCCESS at exit 0 — harflow_mcp reports completed with a warning naming what was denied (vibe's policy). On agy 1.2.14 a denied file write reads DONE and result.denied_actions identifies the denial. On agy 1.6.4 a denied file write or edit reads ERROR";
const PLAN_CAVEAT: &str = "read_only is agy's plan mode: workspace file writes and mutating commands (touch, git commit) are denied by agy's own permission layer, read-only commands (git status) run without approval, and plan artifacts are written under ~/.gemini/antigravity-cli/brain/<id>/ — outside the repo, and allowed";
const ACCEPT_EDITS_CAVEAT: &str = "accept-edits auto-approves workspace writes; a write to a path outside the workspace was denied, and mutating commands are still denied — so tests/builds cannot run unless the user's agy settings.json allow-rules permit them";
const SKIP_CAVEAT: &str = "--dangerously-skip-permissions removed every measured restriction: file write, git commit, git push to a local bare remote, curl (HTTP 200) and a write outside the repo all succeeded";
const PUBLISH_COLLAPSE_CAVEAT: &str = "identical mechanism to unrestricted (--dangerously-skip-permissions): assert_safe cannot tell these two freedoms apart from argv alone, and that collapse is deliberate";

pub(super) fn mode(freedom: Freedom) -> Option<&'static str> {
    match freedom {
        Freedom::ReadOnly => Some("plan"),
        Freedom::WriteInRepo => Some("accept-edits"),
        Freedom::Publish | Freedom::Unrestricted => None,
    }
}

pub(super) fn enforcement(options: &LaunchOptions) -> Result<Enforcement, CapabilityRefusal> {
    let freedom = options.freedom;
    network(&ANTIGRAVITY_CAPABILITIES, freedom, options.network)?;
    let mode_caveats: &[&str] = match freedom {
        Freedom::ReadOnly => &[PLAN_CAVEAT],
        Freedom::WriteInRepo => &[ACCEPT_EDITS_CAVEAT],
        Freedom::Publish => &[SKIP_CAVEAT, PUBLISH_COLLAPSE_CAVEAT],
        Freedom::Unrestricted => &[SKIP_CAVEAT],
    };
    Ok(Enforcement {
        freedom,
        mechanism: mode(freedom).map_or_else(
            || "agy --dangerously-skip-permissions".into(),
            |mode| format!("agy --mode {mode}"),
        ),
        os_enforced: false,
        writes_confined: false,
        writable_roots: Vec::new(),
        commit_push_blocked: false,
        direct_commit_commands_denied: false,
        local_commit: LocalCommit::NotEnforced,
        publish_attempts_allowed: matches!(freedom, Freedom::Publish | Freedom::Unrestricted),
        network_access: NetworkAccess::NotControlled,
        caveats: [
            NO_SANDBOX_CAVEAT,
            SETTINGS_CAVEAT,
            SANDBOX_UNUSED_CAVEAT,
            HEADLESS_DENIAL_CAVEAT,
        ]
        .into_iter()
        .chain(mode_caveats.iter().copied())
        .map(str::to_owned)
        .collect(),
    })
}
