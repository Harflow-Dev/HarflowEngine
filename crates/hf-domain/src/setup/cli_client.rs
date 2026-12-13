//! The clients that are driven through their own `mcp add` and `mcp remove` commands: Claude
//! Code, Codex and Antigravity. This holds their command lines, how a finished command is
//! observed, and the output matchers; the rows they produce are in `cli_result`.
use super::{
    client::{ClientId, SERVER_KEY},
    pystr,
};

/// A client of this kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliKind {
    ClaudeCode,
    Codex,
    Antigravity,
}

impl CliKind {
    pub fn of(client: ClientId) -> Option<Self> {
        match client {
            ClientId::ClaudeCode => Some(Self::ClaudeCode),
            ClientId::Codex => Some(Self::Codex),
            ClientId::Antigravity => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub fn client(self) -> ClientId {
        match self {
            Self::ClaudeCode => ClientId::ClaudeCode,
            Self::Codex => ClientId::Codex,
            Self::Antigravity => ClientId::Antigravity,
        }
    }

    /// Where the entry ends up, as the success rows name it.
    pub fn hint(self) -> &'static str {
        match self {
            Self::ClaudeCode => "~/.claude.json, user scope",
            Self::Codex => "~/.codex/config.toml",
            Self::Antigravity => "~/.gemini/config/mcp_config.json",
        }
    }

    fn binary(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "agy",
        }
    }

    /// `mcp add`, with the flags in the order each CLI requires: Antigravity wants them before
    /// the name.
    pub fn add_argv(self, command: &str, path_env: &str) -> Vec<String> {
        let env = ["PATH=", path_env].concat();
        let tail: [&str; 5] = match self {
            Self::ClaudeCode => [SERVER_KEY, "-s", "user", "-e", &env],
            Self::Codex => [SERVER_KEY, "--env", &env, "", ""],
            Self::Antigravity => ["--env", &env, SERVER_KEY, "", ""],
        };
        let mut argv: Vec<String> = [self.binary(), "mcp", "add"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        argv.extend(
            tail.into_iter()
                .filter(|part| !part.is_empty())
                .map(str::to_owned),
        );
        argv.push("--".to_owned());
        argv.push(command.to_owned());
        argv
    }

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
    fn finished(&self) -> Option<(Option<i32>, &str)> {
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
