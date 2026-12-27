//! The command names a platform serves: the gate each read command follows and the
//! assembly of the "choose from" list.
use super::cli_workflow;

/// Commands that need no store.
pub const COMMANDS: [&str; 3] = ["version-info", "state-inspect", "mcp-allowlist"];
/// Commands that read the store, in the order the usage text lists them.
pub const READ_COMMANDS: [&str; 15] = [
    "state-recover",
    "register-artifact",
    "list",
    "status",
    "status-batch",
    "task-list-page",
    "task-events",
    "task-prompt",
    "task-artifacts",
    "recovery-activity",
    "interaction-events",
    "statistics-page",
    "task-list-watch",
    "task-pending-page",
    "task-pending-status",
];
/// Which command groups a platform serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CtlFlags {
    /// Advisory backend inventory, independent of the store and task control.
    pub inventory: bool,
    /// The store-backed reads.
    pub reads: bool,
    /// `state-recover`.
    pub recovery: bool,
    /// Task control: `run`, `resume`, `register-artifact` and `task-artifacts`.
    pub control: bool,
}
impl CtlFlags {
    /// Recovery and control are served exactly with the store-backed reads.
    pub const fn tied(reads: bool) -> Self {
        Self {
            inventory: false,
            reads,
            recovery: reads,
            control: reads,
        }
    }
}
/// `state-recover` follows `recovery`; `register-artifact` and `task-artifacts` follow
/// `control`; the other store-backed reads follow `reads`.
fn read_commands(flags: CtlFlags) -> impl Iterator<Item = &'static str> {
    READ_COMMANDS.into_iter().filter(move |name| match *name {
        "state-recover" => flags.recovery,
        "register-artifact" | "task-artifacts" => flags.control,
        _ => flags.reads,
    })
}
/// Every command name the platform parses, in the order the invalid-choice text lists them.
pub fn choices(flags: CtlFlags) -> Vec<&'static str> {
    let mut choices = COMMANDS.to_vec();
    if flags.inventory {
        choices.push("backends");
    }
    choices.extend(read_commands(flags));
    if flags.reads {
        choices.extend(cli_workflow::READ_COMMANDS);
    }
    choices.extend(cli_workflow::WRITE_COMMANDS);
    choices
}

/// Refusal-only spellings parse independently of platform capabilities.
pub(super) fn refusal_command(command: &str) -> Option<&'static str> {
    Some(match command {
        "launch-settle" => "launch-settle",
        "worktree-remove" => "worktree-remove",
        "scratch" => "scratch",
        "resources-repair" => "resources-repair",
        "resources-release" => "resources-release",
        _ => return None,
    })
}
