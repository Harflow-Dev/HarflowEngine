//! The single classifier that projects a recorded task and process/owner verdicts into
//! the status, activity and reconciliation fields every read reports.
use super::caller::{IdentityVerdict, TERMINAL_STATUSES};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Supervision {
    pub owner: IdentityVerdict,
    pub process: IdentityVerdict,
}
pub fn verdict_label(verdict: IdentityVerdict) -> &'static str {
    match verdict {
        IdentityVerdict::Alive => "alive",
        IdentityVerdict::Dead => "dead",
        IdentityVerdict::Undecidable => "undecidable",
    }
}
pub fn owner_capture(owner: IdentityVerdict) -> crate::event_read::CaptureState {
    match owner {
        IdentityVerdict::Alive => crate::event_read::CaptureState::Live,
        IdentityVerdict::Dead => crate::event_read::CaptureState::LostWithOwner,
        IdentityVerdict::Undecidable => crate::event_read::CaptureState::Unknown,
    }
}

/// A recorded outcome might be a lie about a process that is still running.
pub fn is_unobserved(status: &str, exit_code: Option<i64>) -> bool {
    status == "running" || exit_code.is_none()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Projection {
    pub status: String,
    pub active: bool,
    pub identity_state: &'static str,
    pub needs_reconciliation: bool,
    /// Set when a dead unobserved task is reported `unknown`.
    pub note: Option<&'static str>,
    /// Owner liveness is independent of this unchanged public observation mode.
    pub observation_mode: &'static str,
    pub recovered: bool,
}

const ENDED_NOTE: &str = "process ended; outcome needs inspection";

/// Process and owner verdicts are read only for an unobserved record. A verified live
/// owner keeps its dead child active while it directs the original writer to settle the outcome.
pub fn project(
    status: &str,
    exit_code: Option<i64>,
    process: IdentityVerdict,
    owner: IdentityVerdict,
) -> Projection {
    let unobserved = is_unobserved(status, exit_code);
    let state = if !unobserved {
        "dead"
    } else {
        match process {
            IdentityVerdict::Alive => "alive",
            IdentityVerdict::Dead => "dead",
            IdentityVerdict::Undecidable => "uncertain",
        }
    };
    let active =
        unobserved && (process != IdentityVerdict::Dead || owner == IdentityVerdict::Alive);
    let known = ["cancelled", "completed", "timed_out"].contains(&status);
    let (shown, needs, note) = if active {
        let needs = state == "uncertain" || TERMINAL_STATUSES.contains(&status);
        ("running", needs, None)
    } else if !unobserved || known {
        (status, false, None)
    } else {
        ("unknown", true, Some(ENDED_NOTE))
    };
    Projection {
        status: shown.to_string(),
        active,
        identity_state: state,
        needs_reconciliation: needs,
        note,
        observation_mode: "unknown",
        recovered: true,
    }
}
