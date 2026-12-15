//! Narrow ordinary-stream metadata admission without result or quota authority.
use super::{Limits, normalize};
use hf_domain::backend::BackendError;
use serde_json::Value;

pub(super) fn task_summary(value: &Value, limits: Limits) -> Result<bool, BackendError> {
    if value["type"] != "system" || value["subtype"] != "task_summary" {
        return Ok(false);
    }
    normalize::reject_effects(value)?;
    let fields = value.as_object().ok_or(BackendError::Shape)?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "type" | "subtype" | "session_id" | "parent_tool_use_id" | "detail" | "uuid"
        )
    }) || !root_envelope(value, limits)
    {
        return Err(BackendError::Shape);
    }
    match value.get("detail") {
        None | Some(Value::Null) => (),
        Some(Value::String(text)) if text.len() <= 4096 => (),
        _ => return Err(BackendError::Shape),
    }
    Ok(true)
}

pub(super) fn thinking_tokens(value: &Value, limits: Limits) -> Result<bool, BackendError> {
    if value["type"] != "system" || value["subtype"] != "thinking_tokens" {
        return Ok(false);
    }
    normalize::reject_effects(value)?;
    let fields = value.as_object().ok_or(BackendError::Shape)?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "type"
                | "subtype"
                | "session_id"
                | "parent_tool_use_id"
                | "estimated_tokens"
                | "estimated_tokens_delta"
                | "uuid"
        )
    }) || !root_envelope(value, limits)
    {
        return Err(BackendError::Shape);
    }
    for name in ["estimated_tokens", "estimated_tokens_delta"] {
        if value[name].as_u64().is_none_or(|n| n > 1_000_000_000) {
            return Err(BackendError::Budget);
        }
    }
    Ok(true)
}

pub(super) fn signed_thinking(value: &Value, limits: Limits) -> Result<bool, BackendError> {
    if value["type"] != "assistant" {
        return Ok(false);
    }
    let Some(items) = value["message"]["content"].as_array() else {
        return Ok(false);
    };
    if items.len() != 1 || items[0]["type"] != "thinking" {
        return Ok(false);
    }
    normalize::reject_effects(value)?;
    let item = items[0].as_object().ok_or(BackendError::Shape)?;
    if !root_session(value, limits)
        || item.len() != 3
        || item
            .keys()
            .any(|key| !matches!(key.as_str(), "type" | "thinking" | "signature"))
        || items[0]["thinking"].as_str() != Some("")
        || items[0]["signature"].as_str().is_none_or(str::is_empty)
    {
        return Err(BackendError::Shape);
    }
    Ok(true)
}

fn root_envelope(value: &Value, limits: Limits) -> bool {
    root_session(value, limits)
        && value
            .get("uuid")
            .is_none_or(|uuid| uuid.as_str().is_some_and(dashed_uuid))
}

fn root_session(value: &Value, limits: Limits) -> bool {
    value["session_id"]
        .as_str()
        .is_some_and(|session| normalize::valid_string(session, limits))
        && value.get("parent_tool_use_id").is_none_or(Value::is_null)
}

pub(super) fn dashed_uuid(uuid: &str) -> bool {
    uuid.len() == 36
        && uuid.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

/// Classifies an already strictly admitted root line; the host checks stream binding.
pub fn root_inert_metadata(raw: &[u8]) -> bool {
    if raw.len() > super::STRICT_WIRE_LINE_LIMIT {
        return false;
    }
    let limits = Limits::default();
    let Ok(value) = super::json::parse(raw, limits) else {
        return false;
    };
    if task_summary(&value, limits).unwrap_or(false) {
        return true;
    }
    value["type"] == "rate_limit_event"
        && root_session(&value, limits)
        && normalize::reject_effects(&value).is_ok()
        && value["rate_limit_info"]
            .as_object()
            .and_then(|info| info.get("status"))
            .and_then(Value::as_str)
            == Some("allowed")
}
