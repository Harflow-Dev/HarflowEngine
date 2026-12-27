//! Write-once session publication inside an admitted capture transaction.
use crate::{Error, Result, Store, task_writer::TASK_PROJECTION_BYTES};
use hf_application::task_lifecycle::{InitialProjectionFacts, SessionPublication};
use hf_domain::task_lifecycle::{ExecutionObservation, LifecycleEvidence};
use rusqlite::{OptionalExtension, Row, Transaction, params};

struct RunningFacts {
    session: Option<String>,
    backend: String,
    repo: String,
    started: String,
    title: Option<String>,
    model: Option<String>,
    predecessor: Option<String>,
    chain_root: Option<String>,
}

fn decode(row: &Row<'_>) -> rusqlite::Result<RunningFacts> {
    Ok(RunningFacts {
        session: row.get(0)?,
        backend: row.get(1)?,
        repo: row.get(2)?,
        started: row.get(3)?,
        title: row.get(4)?,
        model: row.get(5)?,
        predecessor: row.get(6)?,
        chain_root: row.get(7)?,
    })
}

pub(crate) fn publish(
    store: &Store,
    tx: &Transaction<'_>,
    current: &LifecycleEvidence,
    previous: &ExecutionObservation,
    publication: &SessionPublication<'_>,
) -> Result<()> {
    let binding = &current.binding;
    let task = binding.task.as_str();
    if current.observation.stdout_end <= previous.stdout_end || current.ownership.child.is_none() {
        return Err(Error::InvalidOwnership);
    }
    let intent = crate::task_runtime::load(store, tx, binding)?.ok_or(Error::InvalidOwnership)?;
    let facts = tx
        .query_row(
            "SELECT session_id,backend,repo_path,started_at,title,model,continuation_of,chain_root
         FROM task_facts WHERE id=?1 AND valid=1 AND status='running'",
            [task],
            decode,
        )
        .optional()?
        .ok_or(Error::InvalidOwnership)?;
    if facts.session.is_some() {
        return Err(Error::SessionAlreadyRecorded);
    }
    validate(&intent, &facts, publication)?;
    let id = publication.id.as_str();
    if tx.execute(
        "UPDATE task_facts SET session_id=?2 WHERE id=?1 AND valid=1 AND status='running' AND session_id IS NULL",
        params![task, id],
    )? != 1 {
        return Err(Error::InvalidOwnership);
    }
    if tx.execute(
        "UPDATE task_headers SET session=?2,header=?3,status=?4 WHERE id=?1",
        params![task, id, publication.header, publication.status],
    )? != 1
    {
        return Err(Error::InvalidOwnership);
    }
    Ok(())
}

fn validate(
    intent: &hf_domain::task_runtime::LaunchIntent,
    facts: &RunningFacts,
    publication: &SessionPublication<'_>,
) -> Result<()> {
    if publication.header.len() > TASK_PROJECTION_BYTES
        || publication.status.len() > TASK_PROJECTION_BYTES
    {
        return Err(Error::InvalidOwnership);
    }
    let predecessor = facts
        .predecessor
        .clone()
        .map(hf_domain::task_read::TaskId::new)
        .transpose()
        .map_err(|_| Error::InvalidOwnership)?;
    publication
        .projection
        .validate(
            intent,
            &InitialProjectionFacts {
                task: &intent.binding.task,
                backend: &facts.backend,
                repo_path: &facts.repo,
                session_id: Some(publication.id.as_str()),
                status: "running",
                started_at: &facts.started,
                title: facts.title.as_deref(),
                model: facts.model.as_deref(),
                continuation_of: predecessor.as_ref(),
                chain_root: facts.chain_root.as_deref(),
            },
            publication.header,
            publication.status,
        )
        .map_err(|_| Error::InvalidOwnership)
}
