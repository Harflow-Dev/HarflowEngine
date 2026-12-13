//! An edit (`--allow` or `--remove`) passes the same mutation gate as Python's and is then
//! refused: no positive human verification exists in this engine yet. Nothing is read, probed or
//! created.
use super::port::AllowlistPort;
use hf_domain::mcp_allowlist::{HUMAN_ONLY_PREFIX, HUMAN_ONLY_REASON};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditRefusal {
    /// A worker marker is present: the caller is not provably a human.
    CallerUndecidable(String),
    HumanOnly(String),
}

impl EditRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::CallerUndecidable(_) => "caller_undecidable",
            Self::HumanOnly(_) => "human_only",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::CallerUndecidable(text) | Self::HumanOnly(text) => text,
        }
    }
}

pub fn refuse_edit(port: &dyn AllowlistPort) -> EditRefusal {
    match crate::worker_marker::refusal(&|name| port.env_bytes(name)) {
        Some(message) => EditRefusal::CallerUndecidable(message),
        None => EditRefusal::HumanOnly([HUMAN_ONLY_PREFIX, HUMAN_ONLY_REASON].concat()),
    }
}
