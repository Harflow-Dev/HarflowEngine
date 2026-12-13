//! Claude enforcement disclosure. Evidence: HarflowMCP 3ce4b9d backends/claude.py:203-266, 1187-1232.
use super::argv::{DISALLOWED_TOOLS, allowed, denies, permission_mode};
use super::capabilities::CLAUDE_CAPABILITIES;
use hf_application::backend_launch::network;
use hf_domain::{
    backend_capabilities::{Enforcement, LocalCommit, NetworkAccess},
    launch_options::{CapabilityRefusal, Freedom, LaunchOptions},
};

const NO_SANDBOX: &str = "no OS sandbox: the agent can read and write outside repo_path, which is only its working directory";
const DENY_PATTERN: &str = "the commit/push deny patterns are evaded by `git -C <path> commit` and `bash -c 'git commit'` (measured), so they stop ordinary work, not deliberate circumvention";
const READ_ONLY_MODE: &str = "read-only is plan mode: an agent-level restriction, so it holds only as long as the agent respects it. Claude may write its built-in plan file under ~/.claude/plans (or CLAUDE_CONFIG_DIR/plans), or a project-contained plansDirectory configured in settings; read_only does not forbid those plan writes";
const WRITE_IN_REPO_MODE: &str = "acceptEdits does additionally gate edits outside the working directory through the permission layer, which a headless run cannot approve (observed: such a write was denied) — useful in practice, but still not an OS boundary";
const PUBLISH_ALLOWLIST: &str = "the deny patterns are dropped and replaced with --allowedTools \"Bash(git commit:*),Bash(git push:*),Bash(gh pr create:*),Bash(gh pr edit:*),Bash(gh pr view:*),Bash(gh pr comment:*),Bash(gh pr review:*),Bash(gh pr checks:*),Bash(gh pr diff:*),Bash(gh pr list:*),Bash(gh repo view:*)\" (measured: dropping the denies alone was NOT sufficient — with acceptEdits and no denies, git commit was still refused with \"This command requires approval\"; the allow-list is the mechanism that actually works). Everything not allow-listed still needs approval, which a headless run cannot give, so it is still refused — this is a genuine middle tier, not a fallback to bypassPermissions. Inherited user rules can grant additional commands, and command-prefix approval is not an OS sandbox. Harflow adds no grant for gh pr merge, gh repo delete, gh release or gh api (including GET): the prefix matcher cannot confine gh api to read requests. Use gh pr view --json or gh repo view --json for supported reads";
const CHAINED_COMMAND: &str = "claude's approval layer refuses a chained command citing each part separately (measured: \"git commit -am wip, echo $?\" was refused even though git commit alone is allow-listed), so bundling an allow-listed command with another still gets the whole thing refused";
const UNRESTRICTED_BYPASS: &str = "bypassPermissions removes that gate, but inherited ask and deny rules can still restrict actions; it is not an OS sandbox";
const UNRESTRICTED_COMPAT_BREAK: &str = "compatibility break: the deny patterns used to apply at unrestricted too, so ordinary git commit/push were refused even there; they are now dropped, same as at publish. Measured (Gate D): bypassPermissions with no --disallowedTools, against a scratch repo with a local bare remote — git commit and git push both succeeded, permission_denials was empty, and the commit landed in both the working repo and the remote";

fn mode_caveats(freedom: Freedom) -> Vec<&'static str> {
    match freedom {
        Freedom::ReadOnly => vec![READ_ONLY_MODE],
        Freedom::WriteInRepo => vec![WRITE_IN_REPO_MODE],
        Freedom::Publish => vec![PUBLISH_ALLOWLIST, CHAINED_COMMAND],
        Freedom::Unrestricted => vec![UNRESTRICTED_BYPASS, UNRESTRICTED_COMPAT_BREAK],
    }
}

fn mechanism(freedom: Freedom) -> String {
    let mode = permission_mode(freedom);
    if denies(freedom) {
        format!("claude --permission-mode {mode} + deny patterns ({DISALLOWED_TOOLS})")
    } else if let Some(allowed) = allowed(freedom) {
        format!("claude --permission-mode {mode} + allow-list ({allowed}), no deny patterns")
    } else {
        format!("claude --permission-mode {mode}, no deny patterns")
    }
}

/// claude.py `enforcement`: the network request is checked first (:1192).
pub(super) fn enforcement(options: &LaunchOptions) -> Result<Enforcement, CapabilityRefusal> {
    let freedom = options.freedom;
    network(&CLAUDE_CAPABILITIES, freedom, options.network)?;
    let denied = denies(freedom);
    let mut caveats = vec![NO_SANDBOX];
    if denied {
        caveats.push(DENY_PATTERN);
    }
    caveats.extend(mode_caveats(freedom));
    Ok(Enforcement {
        freedom,
        mechanism: mechanism(freedom),
        // Claude's restrictions are applied by the agent's own permission layer.
        os_enforced: false,
        writes_confined: false,
        writable_roots: Vec::new(),
        // Committing is discouraged, not prevented: the deny patterns are evaded by `git -C`.
        commit_push_blocked: false,
        direct_commit_commands_denied: denied,
        local_commit: if denied {
            LocalCommit::Denied
        } else {
            LocalCommit::Allowed
        },
        publish_attempts_allowed: matches!(freedom, Freedom::Publish | Freedom::Unrestricted),
        network_access: NetworkAccess::NotControlled,
        caveats: caveats.into_iter().map(str::to_owned).collect(),
    })
}
