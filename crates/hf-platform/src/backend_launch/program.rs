//! What differs between backend programs during discovery.
use hf_domain::task_launch::LaunchRefusal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendProgram {
    Claude,
    Codex,
}

impl BackendProgram {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    /// Codex can print a warning to stderr next to a valid version, with exit code 0.
    pub(super) fn allows_stderr(self) -> bool {
        self == Self::Codex
    }

    pub(super) fn parse_version(self, bytes: &[u8]) -> Result<String, LaunchRefusal> {
        let text = std::str::from_utf8(bytes).map_err(|_| LaunchRefusal::UnsupportedVersion)?;
        let version = match self {
            Self::Claude => text.strip_suffix(" (Claude Code)\n"),
            Self::Codex => text
                .strip_prefix("codex-cli ")
                .and_then(|value| value.strip_suffix('\n')),
        }
        .ok_or(LaunchRefusal::UnsupportedVersion)?;
        if version.len() > 32
            || version.split('.').count() != 3
            || !version
                .split('.')
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(LaunchRefusal::UnsupportedVersion);
        }
        Ok(version.into())
    }
}
