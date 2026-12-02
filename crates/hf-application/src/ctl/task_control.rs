//! Caller-first cancellation and resume refusal over injected task/process ports.
use super::task_reads::{
    Candidate, ReadError, Resolution, StoreFailure, UnknownReason, missing_resolution,
};
use hf_domain::{
    ctl::{
        caller::{IdentityVerdict, PidObservation, verdict},
        task_rows::{ProcessRecord, TaskSummary},
    },
    survivor::ReportingBinding,
    task_lifecycle::CancelRequestOutcome,
    task_read::{Lookup, TaskId},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlFailure {
    Refused(String),
    Read(ReadError),
    InvalidParams(String),
    Unknown(String),
}
impl From<ReadError> for ControlFailure {
    fn from(error: ReadError) -> Self {
        Self::Read(error)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlTarget {
    pub id: TaskId,
    pub resolved_from: Option<String>,
    pub process: Option<ProcessRecord>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelReply {
    pub target: ControlTarget,
    pub outcome: CancelRequestOutcome,
    pub observed_at: String,
    /// The binding read in a fresh snapshot after the request committed. `None` when the
    /// guard refused or the read failed; that never fails the committed cancel.
    pub reporting: Option<ReportingBinding>,
}
pub trait TaskControlPort {
    fn authorize(&self) -> Result<(), ControlFailure>;
    fn resolve(&self, raw: &str) -> Result<ControlTarget, ControlFailure>;
    fn request_cancel(
        &self,
        target: &ControlTarget,
    ) -> Result<(CancelRequestOutcome, String), ControlFailure>;
    fn observe_process(&self, pid: u32) -> PidObservation;
    /// Reads the reporting binding of the target after the request committed.
    fn reporting(&self, _target: &ControlTarget) -> Option<ReportingBinding> {
        None
    }
}
pub trait ControlSnapshotPort {
    fn lookup(&self, id: &TaskId) -> Result<Lookup, StoreFailure>;
    fn summaries(&self, ids: &[TaskId]) -> Result<Vec<TaskSummary>, StoreFailure>;
    fn process(&self, id: &TaskId) -> Result<Option<Option<ProcessRecord>>, StoreFailure>;
}
pub fn cancel(port: &dyn TaskControlPort, raw: &str) -> Result<CancelReply, ControlFailure> {
    port.authorize()?;
    let target = port.resolve(raw)?;
    let (outcome, observed_at) = port.request_cancel(&target)?;
    let reporting = port.reporting(&target);
    Ok(CancelReply {
        target,
        outcome,
        observed_at,
        reporting,
    })
}
pub fn resume(
    port: &dyn TaskControlPort,
    raw: &str,
    text: Option<&str>,
) -> Result<(), ControlFailure> {
    port.authorize()?;
    let target = port.resolve(raw)?;
    if let Some(text) = text {
        if text
            .trim_matches(|c: char| c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c))
            .is_empty()
        {
            return Err(ControlFailure::InvalidParams(
                "text must be a non-empty string when provided".into(),
            ));
        }
        if text.len() > 1_048_576 {
            return Err(ControlFailure::InvalidParams(
                "text must be at most 1 MiB".into(),
            ));
        }
    }
    if process_alive(target.process.as_ref(), port) {
        return Err(ControlFailure::InvalidParams(format!(
            "task {} is still running; wait for it or cancel it before resuming",
            target.id.as_str()
        )));
    }
    Err(ControlFailure::InvalidParams(
        "Resume is unavailable in this checkpoint.".into(),
    ))
}
fn process_alive(record: Option<&ProcessRecord>, port: &dyn TaskControlPort) -> bool {
    let Some(record) = record.filter(|record| record.pid > 0) else {
        return false;
    };
    let observed = port.observe_process(record.pid);
    if observed == PidObservation::Absent {
        return false;
    }
    verdict(record.start.as_ref(), &observed) != IdentityVerdict::Dead
}
pub fn resolve(
    snapshot: &dyn ControlSnapshotPort,
    raw: &str,
) -> Result<ControlTarget, ControlFailure> {
    let id = TaskId::new(raw.to_owned()).map_err(|_| ReadError::InvalidTaskId(raw.into()))?;
    let lookup = snapshot.lookup(&id).map_err(ReadError::Store)?;
    let resolution = |reason| {
        ReadError::Resolution(Resolution::Unknown {
            input: raw.into(),
            reason,
        })
    };
    let found = match lookup {
        Lookup::Found(found) => found,
        Lookup::Ambiguous {
            candidates,
            truncated,
        } => {
            let candidates = snapshot
                .summaries(&candidates)
                .map_err(ReadError::Store)?
                .into_iter()
                .map(|row| Candidate {
                    task_id: row.id.as_str().into(),
                    title: row.title,
                    status: row.status,
                    created_at: row.created_at,
                })
                .collect();
            return Err(ReadError::Resolution(Resolution::Ambiguous {
                input: raw.into(),
                candidates,
                truncated,
            })
            .into());
        }
        Lookup::InvalidPrefix => return Err(resolution(Some(UnknownReason::PrefixTooShort)).into()),
        Lookup::Incomplete => {
            return Err(resolution(Some(UnknownReason::PrefixIndexUnavailable)).into());
        }
        _ => return Err(ReadError::Resolution(missing_resolution(&id)).into()),
    };
    let process = snapshot
        .process(&found)
        .map_err(ReadError::Store)?
        .ok_or_else(|| ReadError::Resolution(missing_resolution(&id)))?;
    Ok(ControlTarget {
        resolved_from: (found != id).then(|| raw.into()),
        id: found,
        process,
    })
}
