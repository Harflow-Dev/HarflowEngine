//! The calling process's ancestry from a scan of `/proc`, and presence observation.
//!
//! Anything undecidable (a vanished or hidden ancestor, a cycle, an oversized table, a
//! malformed stat, an expired deadline) is a failure to look, never a partial chain. An
//! entry refused for permission (`hidepid=1` hides other users' processes) is skipped by the
//! scan: the view needs only the caller's own ancestors, and `chain` fails closed when one
//! of them has no row.
use super::{
    evidence::{gather, pid_observation},
    proc_root,
    stat::{StatRead, read_stat},
};
use hf_application::ctl::task_reads::{ProcessViewPort, ViewFailure};
use hf_domain::ctl::caller::{PidObservation, ProcessView};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The most processes one scan accepts.
pub(crate) const ROW_CAP: usize = 65_536;
/// The most of one command's remaining time the view may take, and its absolute cap.
const VIEW_BUDGET: Duration = Duration::from_secs(2);

/// The process view backed by `/proc`. The proc root is a constructor argument for tests
/// only and is reachable from no argument or environment variable of the command.
#[derive(Clone, Debug)]
pub struct ProcProcessView {
    root: Option<PathBuf>,
}

impl ProcProcessView {
    /// The production view over `/proc`.
    pub const fn system() -> Self {
        Self { root: None }
    }

    /// A view over a synthetic proc root.
    #[cfg(test)]
    pub(crate) fn with_proc_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: Some(root.into()),
        }
    }

    fn root(&self) -> &Path {
        self.root.as_deref().unwrap_or(proc_root())
    }
}

/// Rows `(pid, ppid)` of every numeric entry; vanished and permission-denied entries are
/// skipped, any other unreadable or malformed one fails the scan.
pub(crate) fn scan(root: &Path, limit: Instant) -> Option<HashMap<u32, u32>> {
    let mut rows = HashMap::new();
    for entry in std::fs::read_dir(root).ok()? {
        if Instant::now() >= limit {
            return None;
        }
        let entry = entry.ok()?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .filter(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        match read_stat(root, pid) {
            StatRead::Parsed(stat) => {
                rows.insert(pid, stat.ppid);
                if rows.len() > ROW_CAP {
                    return None;
                }
            }
            skipped if skipped.is_gone() || skipped.is_denied() => {}
            StatRead::Unreadable(_) => return None,
        }
    }
    (!rows.is_empty()).then_some(rows)
}

/// The complete ancestor chain of `pid`, nearest first, excluding `pid` and the stopping
/// pid. The chain must end at parent 0 or 1; a missing ancestor or a cycle is `None`.
pub(crate) fn chain(pid: u32, rows: &HashMap<u32, u32>, limit: Instant) -> Option<Vec<u32>> {
    let mut ancestors: Vec<u32> = Vec::new();
    let mut parent = *rows.get(&pid)?;
    while parent > 1 {
        if Instant::now() >= limit || parent == pid || ancestors.contains(&parent) {
            return None;
        }
        ancestors.push(parent);
        parent = *rows.get(&parent)?;
    }
    Some(ancestors)
}

impl ProcessViewPort for ProcProcessView {
    fn view(&self, deadline: Instant) -> Result<ProcessView, ViewFailure> {
        let now = Instant::now();
        let limit = now + (deadline.saturating_duration_since(now) / 2).min(VIEW_BUDGET);
        let pid = std::process::id();
        let rows = scan(self.root(), limit).ok_or(ViewFailure)?;
        let ancestors = chain(pid, &rows, limit).ok_or(ViewFailure)?;
        let session = nix::unistd::getsid(None).map_err(|_| ViewFailure)?;
        if Instant::now() >= limit {
            return Err(ViewFailure);
        }
        Ok(ProcessView {
            pid,
            session: i64::from(session.as_raw()),
            ancestors,
        })
    }

    /// Only a failed read plus ESRCH under a stable boot id proves absence; any other
    /// unreadable pid, including another user's, stays unknown.
    fn observe(&self, pid: u32) -> PidObservation {
        if !i32::try_from(pid).is_ok_and(|native| native > 1) {
            return PidObservation::Unknown;
        }
        pid_observation(&gather(self.root(), pid))
    }
}
