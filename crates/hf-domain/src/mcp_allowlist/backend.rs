//! The six harnesses in Python's `BACKENDS` order and where each keeps its configuration.
use crate::setup::pypath::pathlib;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Claude,
    Codex,
    Opencode,
    Vibe,
    Antigravity,
    Cursor,
}

pub const BACKENDS: [Backend; 6] = [
    Backend::Claude,
    Backend::Codex,
    Backend::Opencode,
    Backend::Vibe,
    Backend::Antigravity,
    Backend::Cursor,
];

/// Where the file lives: `var` (when set, even empty) or else `home/home_rel`, then `subdir`,
/// then `file`. `preferred` replaces `file` when that file exists.
#[derive(Clone, Copy, Debug)]
pub struct Location {
    pub var: Option<&'static str>,
    pub home_rel: &'static str,
    pub subdir: Option<&'static str>,
    pub file: &'static str,
    pub preferred: Option<&'static str>,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Vibe => "vibe",
            Self::Antigravity => "antigravity",
            Self::Cursor => "cursor",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        BACKENDS.into_iter().find(|backend| backend.name() == text)
    }

    pub fn detail_prefix(self) -> &'static str {
        match self {
            Self::Vibe => "Vibe requires individual server/tool entries. ",
            _ => "",
        }
    }

    pub fn location(self) -> Location {
        let at = |var, home_rel, file| Location {
            var,
            home_rel,
            subdir: None,
            file,
            preferred: None,
        };
        match self {
            Self::Claude => at(Some("CLAUDE_CONFIG_DIR"), ".claude", "settings.json"),
            Self::Codex => at(Some("CODEX_HOME"), ".codex", "config.toml"),
            Self::Vibe => at(Some("VIBE_HOME"), ".vibe", "config.toml"),
            Self::Antigravity => at(None, ".gemini/antigravity-cli", "settings.json"),
            Self::Cursor => at(None, ".cursor", "mcp.json"),
            Self::Opencode => Location {
                subdir: Some("opencode"),
                preferred: Some("opencode.jsonc"),
                ..at(Some("XDG_CONFIG_HOME"), ".config", "opencode.json")
            },
        }
    }
}

/// `Path(base) / name` as pathlib spells it: `base` is normalized first, and an empty base is the
/// current directory, which a join drops.
pub fn join(base: &str, name: &str) -> String {
    let base = pathlib(base);
    if base == "." {
        pathlib(name)
    } else if base.ends_with('/') {
        pathlib(&[base.as_str(), name].concat())
    } else {
        pathlib(&[base.as_str(), "/", name].concat())
    }
}

impl Location {
    /// The directory holding the file. `var_value` is the override when it is set; `home` is
    /// `Path.home()`, needed only when the override is not set.
    pub fn directory(&self, var_value: Option<&str>, home: Option<&str>) -> Option<String> {
        let base = match var_value {
            Some(value) => pathlib(value),
            None => join(home?, self.home_rel),
        };
        Some(self.subdir.map_or(base.clone(), |sub| join(&base, sub)))
    }
}
