//! Syntactic background observations without task or execution authority.
use super::{Limits, json, normalize};
use hf_domain::backend::BackendError;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundFrame {
    pub session_id: String,
    pub task_id: String,
    pub run_id: Option<String>,
    pub tool_use_id: Option<String>,
    pub kind: BackgroundKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackgroundKind {
    Started { backgrounded: bool },
    Progress,
    UpdateCompleted,
    UpdateKilled,
    NotificationCompleted,
    NotificationStopped,
}

/// Decode one complete root record, optionally terminated by LF or CRLF.
pub fn decode_background_frame(
    raw: &[u8],
    expected_session: &str,
    limits: Limits,
) -> Result<Option<BackgroundFrame>, BackendError> {
    let limits = limits.validate()?;
    let body = raw
        .strip_suffix(b"\r\n")
        .or_else(|| raw.strip_suffix(b"\n"))
        .unwrap_or(raw);
    if body.len() > limits.max_line_bytes {
        return Err(BackendError::Budget);
    }
    if body.iter().any(|b| matches!(b, b'\r' | b'\n')) {
        return Err(BackendError::Shape);
    }
    let value = json::parse(body, limits)?;
    classify_background_value(&value, expected_session, limits)
}

pub(super) fn classify_background_value(
    value: &Value,
    expected_session: &str,
    limits: Limits,
) -> Result<Option<BackgroundFrame>, BackendError> {
    let fields = value.as_object().ok_or(BackendError::Shape)?;
    let source = fields
        .get("type")
        .and_then(Value::as_str)
        .ok_or(BackendError::Shape)?;
    if source != "system" {
        return Ok(None);
    }
    let subtype = fields
        .get("subtype")
        .and_then(Value::as_str)
        .ok_or(BackendError::Shape)?;
    if !matches!(
        subtype,
        "task_started" | "task_updated" | "task_notification"
    ) {
        return Ok(None);
    }
    normalize::reject_effects(value)?;
    let session_id = identifier(value, "session_id", limits)?;
    if session_id != expected_session {
        return Err(BackendError::Session);
    }
    root_parent(value, limits)?;
    let task_id = identifier(value, "task_id", limits)?;
    if session_id.len().saturating_add(task_id.len()) > limits.max_event_bytes {
        return Err(BackendError::Budget);
    }
    let run_id = optional_identifier(value, "run_id", limits)?;
    let tool_use_id = optional_identifier(value, "tool_use_id", limits)?;
    if session_id.len()
        + task_id.len()
        + run_id.as_ref().map_or(0, String::len)
        + tool_use_id.as_ref().map_or(0, String::len)
        > limits.max_event_bytes
    {
        return Err(BackendError::Budget);
    }
    let kind = kind(value, subtype)?;
    Ok(Some(BackgroundFrame {
        session_id,
        task_id,
        run_id,
        tool_use_id,
        kind,
    }))
}

pub(super) fn root_parent(value: &Value, limits: Limits) -> Result<(), BackendError> {
    match value.get("parent_tool_use_id") {
        None | Some(Value::Null) => Ok(()),
        Some(_) => {
            identifier(value, "parent_tool_use_id", limits)?;
            Err(BackendError::Unsupported)
        }
    }
}

pub(super) fn identifier(value: &Value, key: &str, limits: Limits) -> Result<String, BackendError> {
    let text = value
        .get(key)
        .and_then(Value::as_str)
        .ok_or(BackendError::Shape)?;
    if text.len() > limits.max_identifier_bytes {
        return Err(BackendError::Budget);
    }
    if !normalize::valid_string(text, limits) {
        return Err(BackendError::Shape);
    }
    Ok(text.to_owned())
}

fn kind(value: &Value, subtype: &str) -> Result<BackgroundKind, BackendError> {
    match subtype {
        "task_started" => Ok(BackgroundKind::Started {
            backgrounded: value
                .get("is_backgrounded")
                .and_then(Value::as_bool)
                .ok_or(BackendError::Shape)?,
        }),
        "task_updated" => {
            let patch = value
                .get("patch")
                .and_then(Value::as_object)
                .ok_or(BackendError::Shape)?;
            if let Some(state) = patch.get("is_backgrounded") {
                return Err(if state.is_boolean() {
                    BackendError::Unsupported
                } else {
                    BackendError::Shape
                });
            }
            match patch.get("status") {
                None => Ok(BackgroundKind::Progress),
                Some(Value::String(status)) => match status.as_str() {
                    "completed" => Ok(BackgroundKind::UpdateCompleted),
                    "killed" => Ok(BackgroundKind::UpdateKilled),
                    _ => Err(BackendError::Unsupported),
                },
                _ => Err(BackendError::Shape),
            }
        }
        "task_notification" => match value
            .get("status")
            .and_then(Value::as_str)
            .ok_or(BackendError::Shape)?
        {
            "completed" => Ok(BackgroundKind::NotificationCompleted),
            "stopped" => Ok(BackgroundKind::NotificationStopped),
            _ => Err(BackendError::Unsupported),
        },
        _ => Err(BackendError::Unsupported),
    }
}

fn optional_identifier(
    value: &Value,
    key: &str,
    limits: Limits,
) -> Result<Option<String>, BackendError> {
    if value.get(key).is_none() {
        return Ok(None);
    }
    identifier(value, key, limits).map(Some)
}
