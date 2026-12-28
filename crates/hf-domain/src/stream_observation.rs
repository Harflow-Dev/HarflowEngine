//! Backend-neutral stream facts and their accumulation.
//! Evidence: HarflowMCP 3ce4b9d backends/base.py `Accumulator`, backends/claude.py `ingest`.
//! `awaiting_input` and `normalize_errors` are deliberately absent: live multi-result handling is a later slice.

/// Canonical JSON text produced by an interface decoder; opaque in the domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonText(pub String);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultClass {
    Success,
    Error,
    TurnCap,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalResult {
    /// At most 100 characters.
    pub subtype: String,
    pub is_error: bool,
    pub class: ResultClass,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticSource {
    Stream(&'static str),
    Stderr,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResetAt {
    Number(JsonText),
    Text(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureDiagnostic {
    pub category: &'static str,
    pub reason: &'static str,
    pub source: DiagnosticSource,
    pub reset_at: Option<ResetAt>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedModel {
    pub model: Option<String>,
    pub provenance: &'static str,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Denial {
    pub tool_use_id: Option<String>,
    pub body: JsonText,
}
pub use crate::stream_accumulator::StreamAccumulator;
pub use crate::stream_accumulator::turn_records::{FinishedTurn, TurnFacts, TurnLimit, TurnRecord};
pub use crate::stream_usage::{Usage, UsageDelta};
#[derive(Clone, Debug, PartialEq)]
pub struct ResultFacts {
    pub terminal: TerminalResult,
    pub summary: Option<String>,
    pub num_turns: Option<u64>,
    pub cost: Option<f64>,
    pub usage: Option<UsageDelta>,
    /// Ids named by this result's `permission_denials`.
    pub denial_ids: Vec<String>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum StreamRecord {
    Turn(TurnRecord),
    Session(String),
    TurnActivity,
    Diagnostic(FailureDiagnostic),
    Init {
        mcp_servers: Option<JsonText>,
        tool_count: Option<u64>,
        model: Option<String>,
    },
    BackgroundOpened {
        id: String,
        description: String,
    },
    BackgroundClosed(String),
    /// Full replacement: the decoder has already unioned and merged.
    Denials(Vec<Denial>),
    Result(ResultFacts),
    FinalMessage(String),
    TurnCompleted {
        usage: Option<Usage>,
    },
    /// Sets the terminal only; a later `TurnCompleted` supersedes it.
    ProvisionalError {
        subtype: String,
    },
    RunFailed {
        subtype: String,
    },
    Notice(String),
    Unparsable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitObservation {
    Code(i32),
    Signal(i32),
    Unobserved,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalStatus {
    Completed,
    Failed,
    TimedOut,
    Cancelled,
}
impl TerminalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn terminal_status_strings() {
        assert_eq!(TerminalStatus::Completed.as_str(), "completed");
        assert_eq!(TerminalStatus::Failed.as_str(), "failed");
        assert_eq!(TerminalStatus::TimedOut.as_str(), "timed_out");
        assert_eq!(TerminalStatus::Cancelled.as_str(), "cancelled");
    }
}
