//! How each CLI client's output is read: Claude Code's case-insensitive signatures and the whole
//! line matchers of the others. A matcher is false for any command that did not finish, so an
//! untrusted observation is never read for a confirmation.
use super::{cli_client::Observed, pystr};

fn contains(observed: &Observed, exit: i32, signature: &str) -> bool {
    observed.finished().is_some_and(|(code, output)| {
        code == Some(exit) && output.to_lowercase().contains(signature)
    })
}

/// Claude Code's collision, whole: `MCP server harflow already exists in user config`.
pub fn claude_says_already_exists(observed: &Observed) -> bool {
    contains(observed, 1, "mcp server harflow already exists in")
}

/// Claude Code's absence: `No MCP server named "harflow" in user scope`.
pub fn claude_says_not_found(observed: &Observed) -> bool {
    contains(observed, 1, "no mcp server named \"harflow\"")
}

/// Some complete line, stripped and lower-cased, equals `expected` (already lower-case).
fn whole_line(output: &str, expected: &str) -> bool {
    pystr::splitlines(output)
        .into_iter()
        .any(|line| pystr::strip(line).to_lowercase() == expected)
}

fn says(observed: &Observed, exit: i32, expected: &str) -> bool {
    observed
        .finished()
        .is_some_and(|(code, output)| code == Some(exit) && whole_line(output, expected))
}

pub fn codex_says_removed(observed: &Observed) -> bool {
    says(observed, 0, "removed global mcp server 'harflow'.")
}

pub fn codex_says_not_found(observed: &Observed) -> bool {
    says(observed, 0, "no mcp server named 'harflow' found.")
}

pub fn antigravity_says_removed(observed: &Observed) -> bool {
    says(observed, 0, "removed mcp server \"harflow\"")
}

pub fn antigravity_says_not_found(observed: &Observed) -> bool {
    says(observed, 1, "error: mcp server \"harflow\" not found")
}

/// Mistral Vibe's sentences, each a whole line and, except the name conflict, on exit 0.
pub fn vibe_says_added(observed: &Observed) -> bool {
    says(observed, 0, "added mcp server `harflow`.")
}

pub fn vibe_says_already_configured(observed: &Observed) -> bool {
    says(observed, 0, "mcp server `harflow` is already configured.")
}

pub fn vibe_says_removed(observed: &Observed) -> bool {
    says(observed, 0, "removed mcp server `harflow`.")
}

pub fn vibe_says_not_configured(observed: &Observed) -> bool {
    says(
        observed,
        0,
        "mcp server `harflow` is not configured in the user config.",
    )
}

/// The argparse-level collision (same name, different settings). The wording identifies it, so
/// any exit code counts; the caller only asks after an `add` that did not exit 0.
pub fn vibe_says_name_conflict(observed: &Observed) -> bool {
    observed.finished().is_some_and(|(_, output)| {
        whole_line(
            output,
            "vibe mcp: error: mcp server name `harflow` is already configured.",
        )
    })
}
