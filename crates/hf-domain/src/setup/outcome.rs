//! What an install, dry-run or uninstall reports for each client, and the rules over those rows.
use super::client::ClientId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Applied,
    Previewed,
    Skipped,
    Failed,
    Unknown,
    Removed,
    NotInstalled,
}

impl Status {
    /// Whether the client's entry was written or previewed.
    fn progressed(self) -> bool {
        self == Self::Applied || self == Self::Previewed
    }

    /// Whether the outcome is a failure or leaves the config in doubt.
    fn problem(self) -> bool {
        self == Self::Failed || self == Self::Unknown
    }

    /// Whether the client's configuration changed.
    fn changed(self) -> bool {
        self == Self::Applied || self == Self::Removed
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Previewed => "previewed",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Removed => "removed",
            Self::NotInstalled => "not_installed",
        }
    }
}

/// One client's outcome. `detail` is one line; `steps` and `diagnostics` hang beneath it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientResult {
    pub client: ClientId,
    pub status: Status,
    pub detail: String,
    pub steps: Vec<String>,
    pub diagnostics: Vec<String>,
}

impl ClientResult {
    pub fn new(client: ClientId, status: Status, detail: impl Into<String>) -> Self {
        Self {
            client,
            status,
            detail: detail.into(),
            steps: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    pub fn failed(client: ClientId, detail: impl Into<String>) -> Self {
        Self::new(client, Status::Failed, detail)
    }

    pub fn with_steps(mut self, steps: Vec<String>) -> Self {
        self.steps = steps;
        self
    }

    pub fn with_diagnostics(mut self, diagnostics: Vec<String>) -> Self {
        self.diagnostics = diagnostics;
        self
    }
}

/// Install and dry-run: 1 when anything failed or is unknown, or when nothing was applied or
/// previewed.
pub fn install_exit_code(results: &[ClientResult]) -> i32 {
    let progressed = results.iter().any(|row| row.status.progressed());
    let problems = results.iter().any(|row| row.status.problem());
    i32::from(problems || !progressed)
}

/// Uninstall: 1 only for a failed or unknown row; nothing removed is still success.
pub fn uninstall_exit_code(results: &[ClientResult]) -> i32 {
    i32::from(results.iter().any(|row| row.status.problem()))
}

const RESTART: &str = "restart it to pick up the change.";
const NO_RESTART: &str = "no restart needed; a new session reads its config.";
const CURSOR: &str = "A new Cursor session reads the global ~/.cursor/mcp.json. Setup approves the server only for the home directory; a project that still says it needs approval needs `agent mcp enable` for this server, run from that project. Signing into the Cursor editor does not sign in the agent CLI: run `agent login` or set CURSOR_API_KEY, then confirm `agent status` reports an access token. That check uses the current HOME.";

/// What to do after this client changed, phrased to follow its label.
pub fn post_apply_note(client: ClientId) -> &'static str {
    match client {
        ClientId::ClaudeDesktop => RESTART,
        ClientId::Cursor => CURSOR,
        _ => NO_RESTART,
    }
}

/// The advice for clients that actually changed, grouped by identical text in first-seen order.
pub fn closing_notes(results: &[ClientResult]) -> Vec<String> {
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for row in results.iter().filter(|row| row.status.changed()) {
        let note = post_apply_note(row.client);
        match groups.iter_mut().find(|(seen, _)| *seen == note) {
            Some((_, labels)) => labels.push(row.client.label()),
            None => groups.push((note, Vec::from([row.client.label()]))),
        }
    }
    groups
        .into_iter()
        .map(|(note, labels)| [&labels.join(", "), ": ", note].concat())
        .collect()
}

/// `closing_notes` for one row.
pub fn follow_up(row: &ClientResult) -> Option<String> {
    row.status
        .changed()
        .then(|| [row.client.label(), ": ", post_apply_note(row.client)].concat())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn row(client: ClientId, status: Status) -> ClientResult {
        ClientResult::new(client, status, "d")
    }

    #[test]
    fn install_exit_needs_progress_and_no_problem() {
        let ok = row(ClientId::Codex, Status::Applied);
        let skipped = row(ClientId::Vibe, Status::Skipped);
        assert_eq!(install_exit_code(&[ok.clone(), skipped.clone()]), 0);
        assert_eq!(install_exit_code(std::slice::from_ref(&skipped)), 1);
        assert_eq!(install_exit_code(&[]), 1);
        let unknown = row(ClientId::Vibe, Status::Unknown);
        assert_eq!(install_exit_code(&[ok, unknown]), 1);
    }

    #[test]
    fn uninstall_exit_ignores_absence_and_skips() {
        let rows = [
            row(ClientId::Codex, Status::NotInstalled),
            row(ClientId::Opencode, Status::Skipped),
        ];
        assert_eq!(uninstall_exit_code(&rows), 0);
        assert_eq!(uninstall_exit_code(&[]), 0);
        assert_eq!(
            uninstall_exit_code(&[row(ClientId::Codex, Status::Failed)]),
            1
        );
    }

    #[test]
    fn closing_notes_group_by_text_in_first_seen_order() {
        let rows = [
            row(ClientId::Codex, Status::Applied),
            row(ClientId::ClaudeDesktop, Status::Removed),
            row(ClientId::Vibe, Status::Applied),
            row(ClientId::Cursor, Status::Failed),
        ];
        let notes = closing_notes(&rows);
        assert_eq!(
            notes,
            [
                "Codex, Mistral Vibe: no restart needed; a new session reads its config.",
                "Claude desktop app: restart it to pick up the change.",
            ]
        );
        assert_eq!(follow_up(&rows[3]), None);
    }
}
