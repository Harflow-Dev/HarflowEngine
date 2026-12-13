//! Codex enforcement disclosure. Evidence: HarflowMCP 3ce4b9d backends/codex.py:138-172, 1050-1085.
use super::argv::{resolved_network, sandbox_mode};
use super::capabilities::CODEX_CAPABILITIES;
use hf_application::backend_launch::network;
use hf_domain::{
    backend_capabilities::{Enforcement, LocalCommit, NetworkAccess},
    launch_options::{CapabilityRefusal, Freedom, LaunchOptions},
};

const READ_ONLY_MODE: &str =
    "Harflow requests a read-only sandbox; effective write confinement is not established.";
const WORKSPACE_WRITE_MODE: &str = "Harflow requests workspace-write, including temporary directories; effective write confinement is not established.";
const UNRESTRICTED_MODE: &str = "danger-full-access requests no sandbox restrictions.";
/// codex.py `_ORDINARY_EXEC_CAVEATS`, in order; the third speaks of the config-roots observation.
const ORDINARY_EXEC: [&str; 4] = [
    "Ordinary codex exec inherits user and trusted project configuration and allow rules. Allow rules can run commands outside the requested sandbox, bypassing filesystem and network pins even with approval_policy=never.",
    "Ordinary workspace-write exec can persist project trust before loading project configuration. Harflow does not isolate or suppress these inputs; trust/configuration policy remains unchanged.",
    "Configured writable_roots are partial observations of the user config file only, not complete effective authority. Project, managed, profile and other configuration inputs may differ; absent, unreadable or malformed settings do not establish absence of additional authority.",
    "Inherited MCP servers can start outside the worker sandbox; sandbox pins do not confine their startup or tools.",
];
const NETWORK_CAVEAT: &str = "The requested network enable pin permits general sandbox network access, not a Git-only exception or proof of reachability.";
const NETWORK_AT_WRITE_IN_REPO: &str = "network=True uses publish's default argv, but publishing was not authorized; Codex has no per-command commit deny list.";

fn mode_caveat(freedom: Freedom) -> &'static str {
    match freedom {
        Freedom::ReadOnly => READ_ONLY_MODE,
        Freedom::WriteInRepo | Freedom::Publish => WORKSPACE_WRITE_MODE,
        Freedom::Unrestricted => UNRESTRICTED_MODE,
    }
}
fn base_roots(freedom: Freedom) -> &'static [&'static str] {
    match freedom {
        Freedom::ReadOnly => &[],
        Freedom::WriteInRepo | Freedom::Publish => &["the working directory", "/tmp", "$TMPDIR"],
        Freedom::Unrestricted => &["anywhere the user can write"],
    }
}
/// codex.py `WRITABLE_ROOTS` plus the configured observation, applied at workspace-write only and
/// appended in order with order-preserving de-duplication.
fn writable_roots(freedom: Freedom, configured: &[String]) -> Vec<String> {
    let observed = if sandbox_mode(freedom) == "workspace-write" {
        configured
    } else {
        &[]
    };
    let mut roots: Vec<String> = Vec::new();
    for root in base_roots(freedom)
        .iter()
        .map(|r| (*r).to_owned())
        .chain(observed.iter().cloned())
    {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// codex.py `enforcement`: the network request is checked first (through `_resolve_network`).
/// Every cell reports requested pins only: effective inherited authority is not established.
pub(super) fn enforcement(
    options: &LaunchOptions,
    configured_roots: &[String],
) -> Result<Enforcement, CapabilityRefusal> {
    let freedom = options.freedom;
    network(&CODEX_CAPABILITIES, freedom, options.network)?;
    let mode = sandbox_mode(freedom);
    let enabled = resolved_network(options);
    let mut mechanism = format!("codex sandbox: {mode}");
    if let Some(pair) = super::argv::network_pair(options) {
        mechanism.push_str(&format!(" + -c {pair}"));
    }
    mechanism.push_str("; requested pins, effective inherited authority unestablished");
    let mut caveats = vec![mode_caveat(freedom)];
    caveats.extend(ORDINARY_EXEC);
    if mode == "workspace-write" && enabled {
        caveats.push(NETWORK_CAVEAT);
        if freedom == Freedom::WriteInRepo {
            caveats.push(NETWORK_AT_WRITE_IN_REPO);
        }
    }
    Ok(Enforcement {
        freedom,
        mechanism,
        os_enforced: false,
        writes_confined: false,
        writable_roots: writable_roots(freedom, configured_roots),
        commit_push_blocked: false,
        // Codex has no per-command deny list, so neither claim can be made.
        direct_commit_commands_denied: false,
        local_commit: LocalCommit::NotEnforced,
        publish_attempts_allowed: matches!(freedom, Freedom::Publish | Freedom::Unrestricted),
        // A requested disable pin is not a claim, so it is `not_controlled`, never `blocked`.
        network_access: match (freedom, enabled) {
            (Freedom::Unrestricted, _) => NetworkAccess::Unrestricted,
            (_, true) => NetworkAccess::Enabled,
            (_, false) => NetworkAccess::NotControlled,
        },
        caveats: caveats.into_iter().map(str::to_owned).collect(),
    })
}
