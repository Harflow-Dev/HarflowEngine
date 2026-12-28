use super::{Error, agent_stream::AgentStream, task_projection};
use hf_domain::{task_launch::CliSessionId, task_runtime::LaunchIntentCreate};
use hf_interfaces::task_runtime::{CanonicalSessionProjection, decode_metadata};
use hf_storage::{SessionPublication, TaskCreate};

pub(super) struct StagedSession {
    id: CliSessionId,
    pub(super) task: TaskCreate,
}
impl StagedSession {
    pub(super) fn publication(&self) -> SessionPublication<'_> {
        SessionPublication {
            id: self.id.clone(),
            header: &self.task.header,
            status: &self.task.status,
            projection: &CanonicalSessionProjection,
        }
    }
}

/// Builds the projections for the first session publication.
pub(super) fn stage(
    stream: &AgentStream,
    task: &Option<TaskCreate>,
    intent: &LaunchIntentCreate,
) -> Result<Option<StagedSession>, Error> {
    let AgentStream::Codex(stream) = stream else {
        return Ok(None);
    };
    let task = task.as_ref().ok_or(Error::Refused)?;
    let Some(id) = stream
        .session
        .as_ref()
        .filter(|_| task.facts.session_id.is_none())
    else {
        return Ok(None);
    };
    let mut metadata = decode_metadata(&intent.metadata).map_err(|_| Error::Refused)?;
    metadata.session = Some(id.clone());
    let child = task
        .process
        .as_ref()
        .and_then(|p| p.start.as_ref())
        .ok_or(Error::Refused)?;
    let task = task_projection::create(
        &metadata,
        task.prompt.clone(),
        child,
        &task.facts.started_at,
    )?;
    Ok(Some(StagedSession {
        id: id.clone(),
        task,
    }))
}
