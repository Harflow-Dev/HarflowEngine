//! Codex argv construction. Evidence: HarflowMCP 3ce4b9d backends/codex.py:97-125, 638-722.
use hf_domain::launch_options::{Freedom, LaunchOptions, ReasoningEffort};

/// codex.py `NEVER_ASK[1]`: the literal, double quotes included.
pub(super) const APPROVAL_PAIR: &str = "approval_policy=\"never\"";
pub(super) const NETWORK_ENABLE_PAIR: &str = "sandbox_workspace_write.network_access=true";
pub(super) const NETWORK_DISABLE_PAIR: &str = "sandbox_workspace_write.network_access=false";
/// codex.py:710: above this many UTF-8 bytes (strictly) the prompt moves from argv to stdin.
pub(super) const POSITIONAL_MAX: usize = 32 * 1024;

pub(super) fn sandbox_mode(freedom: Freedom) -> &'static str {
    match freedom {
        Freedom::ReadOnly => "read-only",
        Freedom::WriteInRepo | Freedom::Publish => "workspace-write",
        Freedom::Unrestricted => "danger-full-access",
    }
}
/// codex.py `DEFAULT_NETWORK`: what `network: None` resolves to.
fn default_network(freedom: Freedom) -> bool {
    matches!(freedom, Freedom::Publish | Freedom::Unrestricted)
}
pub(super) fn resolved_network(options: &LaunchOptions) -> bool {
    options
        .network
        .unwrap_or_else(|| default_network(options.freedom))
}
/// The network pair rides only on `workspace-write`; the other sandboxes take none.
pub(super) fn network_pair(options: &LaunchOptions) -> Option<&'static str> {
    (sandbox_mode(options.freedom) == "workspace-write").then(|| {
        if resolved_network(options) {
            NETWORK_ENABLE_PAIR
        } else {
            NETWORK_DISABLE_PAIR
        }
    })
}
pub(super) fn effort_pair(effort: ReasoningEffort) -> String {
    format!("model_reasoning_effort=\"{}\"", effort.as_str())
}
/// A prompt that must not travel in argv: `-` itself, or longer than the argv budget.
pub(super) fn uses_stdin(prompt: &str) -> bool {
    prompt == "-" || prompt.len() > POSITIONAL_MAX
}

/// codex.py `_options` after `exec`. An empty model adds no `-m` (codex.py:718).
pub(super) fn options(cwd: &str, launch: &LaunchOptions) -> Vec<String> {
    let mut args: Vec<String> = ["exec", "--json", "--skip-git-repo-check", "-C"]
        .iter()
        .map(|s| (*s).into())
        .collect();
    args.extend([
        cwd.into(),
        "-s".into(),
        sandbox_mode(launch.freedom).into(),
        "-c".into(),
        APPROVAL_PAIR.into(),
    ]);
    if let Some(pair) = network_pair(launch) {
        args.extend(["-c".into(), pair.into()]);
    }
    if let Some(model) = launch.model.as_deref().filter(|m| !m.is_empty()) {
        args.extend(["-m".into(), model.into()]);
    }
    if let Some(effort) = launch.reasoning_effort {
        args.extend(["-c".into(), effort_pair(effort)]);
    }
    args
}
