//! Guarded inventory snapshots are validated metadata, never tracked requirements.
use super::{Limits, background, normalize};
use hf_domain::backend::BackendError;
use serde_json::Value;

pub(super) fn classify(
    value: &Value,
    expected_session: &str,
    limits: Limits,
) -> Result<bool, BackendError> {
    if value["type"] != "system" || value["subtype"] != "background_tasks_changed" {
        return Ok(false);
    }
    normalize::reject_effects(value)?;
    let session = background::identifier(value, "session_id", limits)?;
    if session != expected_session {
        return Err(BackendError::Session);
    }
    background::root_parent(value, limits)?;
    let tasks = value["tasks"].as_array().ok_or(BackendError::Shape)?;
    if tasks.len() > 64 {
        return Err(BackendError::Budget);
    }
    let mut ids = Vec::new();
    let mut bytes = session.len();
    if bytes > limits.max_event_bytes {
        return Err(BackendError::Budget);
    }
    for task in tasks {
        let id = background::identifier(task, "task_id", limits)?;
        if ids.contains(&id) {
            return Err(BackendError::Shape);
        }
        let run = background::identifier(task, "run_id", limits)?;
        let kind = background::identifier(task, "task_type", limits)?;
        let description = task["description"].as_str().ok_or(BackendError::Shape)?;
        if description.len() > 4096 {
            return Err(BackendError::Budget);
        }
        bytes = bytes
            .saturating_add(id.len())
            .saturating_add(run.len())
            .saturating_add(kind.len())
            .saturating_add(description.len());
        if bytes > limits.max_event_bytes {
            return Err(BackendError::Budget);
        }
        ids.push(id);
    }
    Ok(true)
}
