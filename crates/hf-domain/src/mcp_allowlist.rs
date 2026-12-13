//! Pure values for `harflow-ctl mcp-allowlist`: the harnesses, where each keeps its global MCP
//! approval rules, how those rules read as `server/tool` entries, and the texts of the answer.
pub mod backend;
pub mod entries;
pub mod entry_name;
pub mod pytype;
pub mod version;

/// The answer of a read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowlist {
    pub backend: &'static str,
    pub supported: bool,
    pub config_path: String,
    pub entries: Vec<String>,
    pub detail: String,
}

pub const GLOBAL_DETAIL: &str =
    "Global rules apply to future sessions. Harness deny rules and project overrides still apply.";
pub const INSTALL_OPENCODE: &str =
    "Install OpenCode before editing its native approval configuration.";
pub const UNVERIFIED_OPENCODE: &str = "Could not verify the installed OpenCode permissions schema.";
pub const NEWER_OPENCODE: &str = "This OpenCode version uses a different permissions schema; global approval editing is not supported yet.";
pub const CURSOR_DETAIL: &str =
    "Cursor MCP approvals are per project directory and are not edited by Harflow.";
pub const HUMAN_ONLY_PREFIX: &str = "Only a verified human may change global MCP approval rules: ";
pub const HUMAN_ONLY_REASON: &str =
    "positive human verification is not available in this engine yet";
