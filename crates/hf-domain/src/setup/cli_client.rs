//! The clients that are driven through their own `mcp add` and `mcp remove` commands: Claude
//! Code, Codex, Opencode (add only), Vibe and Antigravity. This holds their command lines and how
//! a finished command is observed; the output matchers are in `cli_match` and the rows in
//! `cli_result` and `vibe_result`.
use super::{
    client::{ClientId, SERVER_KEY},
    pystr,
};

/// A client of this kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliKind {
    ClaudeCode,
    Codex,
    Opencode,
    Vibe,
    Antigravity,
}

impl CliKind {
    pub fn of(client: ClientId) -> Option<Self> {
        match client {
            ClientId::ClaudeCode => Some(Self::ClaudeCode),
            ClientId::Codex => Some(Self::Codex),
            ClientId::Opencode => Some(Self::Opencode),
            ClientId::Vibe => Some(Self::Vibe),
            ClientId::Antigravity => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub fn client(self) -> ClientId {
        match self {
            Self::ClaudeCode => ClientId::ClaudeCode,
            Self::Codex => ClientId::Codex,
            Self::Opencode => ClientId::Opencode,
            Self::Vibe => ClientId::Vibe,
            Self::Antigravity => ClientId::Antigravity,
        }
    }

    /// Where the entry ends up, as the success rows name it.
    pub fn hint(self) -> &'static str {
        match self {
            Self::ClaudeCode => "~/.claude.json, user scope",
            Self::Codex => "~/.codex/config.toml",
            Self::Opencode => "~/.config/opencode/opencode.jsonc",
            Self::Vibe => "~/.vibe/config.toml",
            Self::Antigravity => "~/.gemini/config/mcp_config.json",
        }
    }

    fn binary(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Vibe => "vibe",
            Self::Antigravity => "agy",
        }
    }

    /// `mcp add`, with the flags in the order each CLI requires: Antigravity wants them before
    /// the name, and Vibe has no `--` separator but takes the command behind `--command`.
    pub fn add_argv(self, command: &str, path_env: &str) -> Vec<String> {
        let env = ["PATH=", path_env].concat();
        let (flags, separated): (Vec<&str>, bool) = match self {
            Self::ClaudeCode => (Vec::from([SERVER_KEY, "-s", "user", "-e", &env]), true),
            Self::Codex | Self::Opencode => (Vec::from([SERVER_KEY, "--env", &env]), true),
            Self::Antigravity => (Vec::from(["--env", &env, SERVER_KEY]), true),
            Self::Vibe => (
                Vec::from([
                    SERVER_KEY,
                    "--transport",
                    "stdio",
                    "--command",
                    command,
                    "--env",
                    &env,
                ]),
                false,
            ),
        };
        let mut argv: Vec<String> = [self.binary(), "mcp", "add"]
            .into_iter()
            .chain(flags)
            .map(str::to_owned)
            .collect();
        if separated {
            argv.push("--".to_owned());
            argv.push(command.to_owned());
        }
        argv
    }

    /// `mcp remove`. opencode has no such command and is never asked to run it.
    pub fn remove_argv(self) -> Vec<String> {
        let mut argv: Vec<String> = [self.binary(), "mcp", "remove", SERVER_KEY]
            .into_iter()
            .map(str::to_owned)
            .collect();
        if self == Self::ClaudeCode {
            argv.push("-s".to_owned());
            argv.push("user".to_owned());
        }
        argv
    }
}

/// How one client command ended, as far as it can be trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Observed {
    /// It finished. `code` is `None` when it never started (the output then says why) and
    /// negative for a signal.
    Exit {
        code: Option<i32>,
        output: String,
    },
    TimedOut,
    /// It ran, but what it printed or whether it ended cannot be relied on; the text says why.
    Untrusted(String),
}

impl Observed {
    pub fn ok(&self) -> bool {
        match self {
            Self::Exit { code, .. } => *code == Some(0),
            _ => false,
        }
    }

    /// The exit code and output of a finished command, `None` for any other observation, so a
    /// matcher cannot be reached by a command that did not finish.
    pub(super) fn finished(&self) -> Option<(Option<i32>, &str)> {
        match self {
            Self::Exit { code, output } => Some((*code, output)),
            _ => None,
        }
    }

    pub fn exit_text(&self) -> String {
        match self {
            Self::Exit {
                code: Some(code), ..
            } => code.to_string(),
            _ => "None".to_owned(),
        }
    }

    /// The tail of the output as a diagnostic, when there is one.
    pub fn tail_lines(&self) -> Vec<String> {
        let Self::Exit { output, .. } = self else {
            return Vec::new();
        };
        Some(pystr::tail(output))
            .filter(|text| !text.is_empty())
            .into_iter()
            .collect()
    }
}

pub use super::cli_match::{
    antigravity_says_not_found, antigravity_says_removed, claude_says_already_exists,
    claude_says_not_found, codex_says_not_found, codex_says_removed, vibe_says_added,
    vibe_says_already_configured, vibe_says_name_conflict, vibe_says_not_configured,
    vibe_says_removed,
};
