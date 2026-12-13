//! The ancestry walk of the reference's `_authority`: the selected task and every task it
//! continues must be readable, acyclic and at most 100. Workflow receipts and builders
//! cannot exist before E6, so nothing else is consulted.
use super::{CallerSnapshot, RegisterFailure};
use hf_domain::{ctl::task_rows::TaskRecord, process::ProcessIdentity, task_read::TaskId};

const WALK_MAX: usize = 100;

/// The facts a registration is authorized by; the write transaction decides them again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authority {
    pub task: TaskId,
    pub process: ProcessIdentity,
    pub status: String,
    pub repo_path: String,
    /// The tasks walked, the selected one first.
    pub lineage: Vec<(TaskId, Option<TaskId>)>,
}

pub(super) fn walk(
    snapshot: &dyn CallerSnapshot,
    record: TaskRecord,
) -> Result<Authority, RegisterFailure> {
    let process = record
        .process
        .as_ref()
        .and_then(|process| process.start.clone())
        .ok_or_else(|| {
            RegisterFailure::artifact("Caller task identity changed or is unavailable")
        })?;
    let mut authority = Authority {
        task: record.facts.id.clone(),
        process,
        status: record.facts.status.clone(),
        repo_path: record.facts.repo_path.clone(),
        lineage: Vec::new(),
    };
    let mut pending: Vec<(TaskRecord, Vec<TaskId>)> = vec![(record, Vec::new())];
    while let Some((current, ancestors)) = pending.pop() {
        let id = current.facts.id.clone();
        if ancestors.contains(&id) {
            return Err(RegisterFailure::artifact("Task ancestry is cyclic"));
        }
        if authority.lineage.iter().any(|(seen, _)| *seen == id) {
            continue;
        }
        authority
            .lineage
            .push((id.clone(), current.facts.continuation_of.clone()));
        if authority.lineage.len() > WALK_MAX {
            return Err(RegisterFailure::artifact(
                "Task ancestry exceeds authority bounds",
            ));
        }
        if let Some(parent) = &current.facts.continuation_of {
            let ancestor = snapshot
                .record(parent)?
                .ok_or_else(|| RegisterFailure::artifact("Task ancestry is unavailable"))?;
            let mut path = ancestors;
            path.push(id);
            pending.push((ancestor, path));
        }
    }
    Ok(authority)
}
