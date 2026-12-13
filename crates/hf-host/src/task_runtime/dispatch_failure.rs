//! Run-path failures before T0: the launch reserve, the retry of a busy root and the
//! mapping of storage errors to the run's refusal texts.
//!
//! `Busy` and `DeadlineExceeded` are `state_busy` (a definite refusal, before T0). That
//! includes the same two errors from the T0 preparation itself (`busy_before_t0`): they
//! arise only from the `io.lock` or claim acquisition before the transaction begins, or from
//! the deadline checks before its commit, so no intent was recorded. SQLite's own `BUSY`
//! inside the transaction is `Sqlite`, never `Busy`, and any other T0 failure stays unknown.
//! Every other storage error stays `invalid_params` with text that names the root and a coarse,
//! fixed kind, and never a prompt, environment or argument:
//!
//! | storage error                                  | kind                 |
//! |------------------------------------------------|----------------------|
//! | `Replaced`                                     | replaced             |
//! | `Fenced`                                       | fenced               |
//! | `CommitLost`                                   | commit lost          |
//! | `WalMissing`                                   | WAL missing          |
//! | `FutureSchema`                                 | newer schema         |
//! | `RecoveryInterrupted`                          | recovery interrupted |
//! | `InvalidRoot` (for example a hard-linked lock) | invalid root         |
//! | `Incompatible`                                 | incompatible store   |
//! | `ForeignStore`                                 | foreign store        |
//! | `UnsupportedLayout`                            | unsupported layout   |
//! | `LimitExceeded`                                | limit exceeded       |
//! | anything else                                  | unavailable          |
use super::{Error, root_open::OpenFailure};
use hf_application::ctl::task_run::RunFailure;
use hf_platform::task_runtime::raw::{PrivateRootError, private_root_error};
use std::{
    path::Path,
    time::{Duration, Instant},
};

/// Time kept for T0, the owner spawn and the handshake after the last acquisition. It is
/// the owner exchange's own deadline (`io::deadline`, five seconds), the longest single
/// stage after the root is open, so a launch that starts at the cutoff still has one full
/// exchange left of the 15-second command deadline.
pub(super) const LAUNCH_RESERVE: Duration = Duration::from_secs(5);

/// Where in the run path a storage error arose.
#[derive(Clone, Copy)]
pub(super) enum Stage {
    Open,
    Initialize,
    Verify,
}

pub(super) fn refused() -> RunFailure {
    RunFailure::Refused("Standalone launch admission refused or incomplete.".into())
}

/// A failed admission: only an environment over the launch bounds has its own text.
pub(super) fn admission(error: &Error) -> RunFailure {
    match error {
        Error::EnvironmentBounds => environment_bounds(),
        _ => refused(),
    }
}

fn environment_bounds() -> RunFailure {
    RunFailure::Refused(
        "The caller environment exceeds the launch bounds (at most 4096 variables, 128 KiB per \
         variable and 768 KiB in total); reduce the environment and retry. No state was changed."
            .into(),
    )
}

pub(super) fn busy() -> RunFailure {
    RunFailure::Busy("State is busy; retry the run. No launch intent was recorded.".into())
}

/// A `Busy` or `DeadlineExceeded` from the T0 preparation: refused before its transaction.
pub(super) fn busy_before_t0(error: &hf_storage::Error) -> RunFailure {
    match error {
        hf_storage::Error::DeadlineExceeded => busy_deadline(),
        _ => busy(),
    }
}

fn busy_deadline() -> RunFailure {
    RunFailure::Busy(
        "State was not available before the launch deadline; retry the run. No launch intent \
         was recorded."
            .into(),
    )
}

/// The failure for a root that stayed unavailable until the cutoff.
pub(super) fn out_of_time() -> RunFailure {
    busy_deadline()
}

pub(super) fn kind(error: &hf_storage::Error) -> &'static str {
    use hf_storage::Error as E;
    match error {
        E::Replaced => "replaced",
        E::Fenced => "fenced",
        E::CommitLost => "commit lost",
        E::WalMissing => "WAL missing",
        E::FutureSchema => "newer schema",
        E::RecoveryInterrupted => "recovery interrupted",
        E::InvalidRoot => "invalid root",
        E::Incompatible => "incompatible store",
        E::ForeignStore => "foreign store",
        E::UnsupportedLayout => "unsupported layout",
        E::LimitExceeded => "limit exceeded",
        _ => "unavailable",
    }
}

fn storage_failure(path: &Path, error: &hf_storage::Error, stage: Stage) -> RunFailure {
    let kind = kind(error);
    let path = path.display();
    match (error, stage) {
        (hf_storage::Error::Busy, _) => busy(),
        (hf_storage::Error::DeadlineExceeded, _) => busy_deadline(),
        (_, Stage::Open) => RunFailure::Refused(format!(
            "State root {path} could not be opened as a Harflow store ({kind}). No state was \
             changed."
        )),
        (_, Stage::Initialize) => RunFailure::Refused(format!(
            "State root {path} could not be initialized as a Harflow store ({kind}). No launch \
             intent was recorded."
        )),
        (_, Stage::Verify) => RunFailure::Refused(format!(
            "State root {path} changed or has participants that cannot be verified ({kind}). No \
             launch intent was recorded."
        )),
    }
}

/// A host error as a run failure; only a storage error carries a kind.
pub(super) fn failure(path: &Path, error: &Error, stage: Stage) -> RunFailure {
    match error {
        Error::Storage(error) => storage_failure(path, error, stage),
        Error::EnvironmentBounds => environment_bounds(),
        _ => refused(),
    }
}

pub(super) fn storage(path: &Path, error: &hf_storage::Error, stage: Stage) -> RunFailure {
    storage_failure(path, error, stage)
}

/// Runs `attempt`, retrying a `Busy` store every `LOCK_RETRY` until `cutoff`. A busy store
/// at the cutoff is returned as the error, to become `state_busy`.
pub(super) fn retrying<T>(
    cutoff: Instant,
    mut attempt: impl FnMut() -> Result<T, Error>,
) -> Result<T, Error> {
    loop {
        match attempt() {
            Err(Error::Storage(hf_storage::Error::Busy))
                if Instant::now() + hf_storage::LOCK_RETRY < cutoff =>
            {
                std::thread::sleep(hf_storage::LOCK_RETRY);
            }
            other => return other,
        }
    }
}

/// The first check failed: the root exists but is not a private directory of the user.
fn root_mode_refused(path: &Path, error: &std::io::Error) -> RunFailure {
    if private_root_error(error) == PrivateRootError::LooseMode {
        return RunFailure::Refused(format!(
            "State root {} allows group or other access; it must be a directory owned by the \
             current user with no group or other permissions. No state was changed.",
            path.display()
        ));
    }
    RunFailure::Refused(format!(
        "State root {} must be an existing, non-symlinked directory at its canonical path, \
         owned by the current user, with no group or other permissions. No state was changed.",
        path.display()
    ))
}

impl From<OpenFailure> for RunFailure {
    fn from(failure: OpenFailure) -> Self {
        match failure {
            OpenFailure::Refused => refused(),
            OpenFailure::NotPrivate { path, error } => root_mode_refused(&path, &error),
            OpenFailure::State(inspection) => RunFailure::State(inspection),
            OpenFailure::Storage { path, error, stage } => storage(&path, &error, stage),
            OpenFailure::OutOfTime => out_of_time(),
        }
    }
}
