//! Workflow status vocabulary and the sets used by state projections.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Pending,
    Starting,
    Building,
    Running,
    Pausing,
    Paused,
    NeedsInput,
    NeedsAttention,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
}

impl RunStatus {
    const ALL: [Self; 12] = [
        Self::Pending,
        Self::Starting,
        Self::Building,
        Self::Running,
        Self::Pausing,
        Self::Paused,
        Self::NeedsInput,
        Self::NeedsAttention,
        Self::Cancelling,
        Self::Completed,
        Self::Failed,
        Self::Cancelled,
    ];

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.as_str() == text)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Starting => "starting",
            Self::Building => "building",
            Self::Running => "running",
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            Self::NeedsInput => "needs_input",
            Self::NeedsAttention => "needs_attention",
            Self::Cancelling => "cancelling",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn is_terminal(self) -> bool {
        [Self::Completed, Self::Failed, Self::Cancelled].contains(&self)
    }

    /// Statuses that retain an attention checkpoint.
    pub fn is_suspended(self) -> bool {
        [Self::NeedsAttention, Self::Paused, Self::Failed].contains(&self)
    }
}

pub const UNSETTLED_ATTEMPTS: &[&str] = &["reserved", "running", "uncertain"];
pub const TERMINAL_RESOURCE_ATTEMPTS: &[&str] =
    &["completed", "failed", "cancelled", "not_started"];

pub(super) fn has_completion_metadata(status: &str) -> bool {
    status == "timed_out" || RunStatus::parse(status).is_some_and(RunStatus::is_terminal)
}

pub(super) fn leaves_suspension(before: &str, after: &str) -> bool {
    (before == "needs_input" || RunStatus::parse(before).is_some_and(RunStatus::is_suspended))
        && ["running", "building", "starting", "pending"].contains(&after)
}

pub const ACTIVE_EXECUTIONS: &[&str] = &["running", "starting", "reserved", "uncertain"];
pub const SETTLED_EXECUTIONS: &[&str] = &[
    "completed",
    "failed",
    "cancelled",
    "blocked",
    "succeeded",
    "timed_out",
];
