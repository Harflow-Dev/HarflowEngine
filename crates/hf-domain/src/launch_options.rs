//! Backend-neutral launch options, plans and the refusals a capability check produces.
//! Evidence: HarflowMCP 3ce4b9d backends/base.py (FREEDOMS, EFFORTS, check_*), server.py.
use crate::py_int::PyInt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Freedom {
    ReadOnly,
    WriteInRepo,
    Publish,
    Unrestricted,
}
impl Freedom {
    pub const ALL: [Freedom; 4] = [
        Freedom::ReadOnly,
        Freedom::WriteInRepo,
        Freedom::Publish,
        Freedom::Unrestricted,
    ];
    /// base.py DEFAULT_FREEDOM.
    pub const DEFAULT: Freedom = Freedom::WriteInRepo;
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::WriteInRepo => "write_in_repo",
            Self::Publish => "publish",
            Self::Unrestricted => "unrestricted",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
    Xhigh,
}
impl ReasoningEffort {
    pub const ALL: [ReasoningEffort; 4] = [Self::Low, Self::Medium, Self::High, Self::Xhigh];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == text)
    }
}

/// A turn cap: 1 through i64::MAX (Python's is unbounded; the narrower bound is ledger P-P05-7).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TurnCap(u64);
impl TurnCap {
    pub fn new(value: i128) -> Option<Self> {
        u64::try_from(value)
            .ok()
            .filter(|v| (1..=i64::MAX as u64).contains(v))
            .map(Self)
    }
    pub fn get(self) -> u64 {
        self.0
    }
    pub fn as_decimal(self) -> String {
        self.0.to_string()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchOptions {
    pub freedom: Freedom,
    pub max_turns: Option<TurnCap>,
    pub model: Option<String>,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub network: Option<bool>,
}
impl LaunchOptions {
    /// The only shape the first public task checkpoint wrote: unrestricted, nothing else.
    pub fn legacy() -> Self {
        Self {
            freedom: Freedom::Unrestricted,
            max_turns: None,
            model: None,
            reasoning_effort: None,
            network: None,
        }
    }
    pub fn is_legacy(&self) -> bool {
        *self == Self::legacy()
    }
}

/// Child prompt transport authority selected by the host, independent of discovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClaudePromptPolicy {
    RecordedMac,
    LinuxStdin,
}
impl ClaudePromptPolicy {
    pub fn extension(self) -> Option<&'static str> {
        match self {
            Self::RecordedMac => None,
            Self::LinuxStdin => Some("claude-prompt-linux-stdin-v1"),
        }
    }
    pub fn from_extension(token: &str) -> Option<Self> {
        (Self::LinuxStdin.extension() == Some(token)).then_some(Self::LinuxStdin)
    }
    pub fn permits(self, shape: StdinShape) -> bool {
        self != Self::LinuxStdin || shape != StdinShape::Positional
    }
}

/// Unvalidated options exactly as the CLI parsed them.
#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct RawLaunchOptions {
    pub freedom: Option<String>,
    pub max_turns: Option<PyInt>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub network: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StdinShape {
    Live,
    Positional,
    PipeOnce,
}
impl StdinShape {
    pub fn token(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Positional => "positional",
            Self::PipeOnce => "pipe_once",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Live, Self::Positional, Self::PipeOnce]
            .into_iter()
            .find(|s| s.token() == text)
    }
    pub fn is_live(self) -> bool {
        self == Self::Live
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StdinPlan {
    /// First user line; the pipe stays open for owner-controlled EOF.
    Live(Vec<u8>),
    /// All bytes, then EOF.
    PipeOnce(Vec<u8>),
    /// /dev/null.
    Null,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchPlan {
    /// Excludes argv[0]. The positional shape carries the prompt after `--`.
    pub args: Vec<String>,
    pub stdin: StdinPlan,
    /// Environment contribution of the backend; empty for Claude.
    pub env: Vec<(String, String)>,
    /// Index in `args` of the token that is the prompt itself, when the prompt travels in argv.
    /// Independent of `stdin`: a backend may put the prompt in argv and still pipe other input.
    /// The prompt token must be the final argument; the template is everything before it.
    pub prompt_arg: Option<usize>,
}
impl LaunchPlan {
    pub fn shape(&self) -> StdinShape {
        match self.stdin {
            StdinPlan::Live(_) => StdinShape::Live,
            StdinPlan::PipeOnce(_) => StdinShape::PipeOnce,
            StdinPlan::Null => StdinShape::Positional,
        }
    }
    /// The digest-bound argv: every argument except the prompt token, which `prompt_digest`
    /// binds. A backend that sets `prompt_arg` must place it last: any other index, or one
    /// past the end, has no template (`None`) and the plan must be refused.
    pub fn template(&self) -> Option<&[String]> {
        match self.prompt_arg {
            None => Some(&self.args),
            Some(index) if index.checked_add(1) == Some(self.args.len()) => {
                Some(&self.args[..index])
            }
            Some(_) => None,
        }
    }
}

pub use crate::launch_refusal::CapabilityRefusal;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchBackend {
    Claude(ClaudePromptPolicy),
    Codex,
}

impl LaunchBackend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude(_) => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn chooses_session(self) -> bool {
        match self {
            Self::Claude(_) => true,
            Self::Codex => false,
        }
    }

    pub fn extension(self) -> Option<&'static str> {
        match self {
            Self::Claude(policy) => policy.extension(),
            Self::Codex => None,
        }
    }

    pub fn permits(
        self,
        shape: StdinShape,
        cap: Option<TurnCap>,
        requirement: crate::task_runtime::BackgroundRequirement,
    ) -> bool {
        match self {
            Self::Claude(policy) => shape.is_live() == cap.is_none() && policy.permits(shape),
            Self::Codex => {
                !shape.is_live()
                    && cap.is_none()
                    && requirement == crate::task_runtime::BackgroundRequirement::Required
            }
        }
    }
}

#[cfg(test)]
mod backend_tests {
    use super::*;
    use crate::task_runtime::BackgroundRequirement::{Incidental, Required};

    #[test]
    fn session_ownership_and_shape_follow_the_backend() {
        let claude = LaunchBackend::Claude(ClaudePromptPolicy::RecordedMac);
        let codex = LaunchBackend::Codex;
        assert!(claude.chooses_session());
        assert!(!codex.chooses_session());
        assert!(claude.permits(StdinShape::Live, None, Incidental));
        assert!(!claude.permits(StdinShape::PipeOnce, None, Required));
        assert!(codex.permits(StdinShape::PipeOnce, None, Required));
        assert!(!codex.permits(StdinShape::PipeOnce, None, Incidental));
    }
}
