//! Measured ordinary permission framing, without denial or tool-completion authority.
use super::{Limits, inert_metadata::dashed_uuid, normalize};
use hf_domain::backend::BackendError;
use serde_json::Value;

pub(super) fn tool_id(value: &Value, limits: Limits) -> Result<Option<&str>, BackendError> {
    if value["type"] != "system" || value["subtype"] != "permission_denied" {
        return Ok(None);
    }
    normalize::reject_effects(value)?;
    let fields = value.as_object().ok_or(BackendError::Shape)?;
    const REQUIRED: [&str; 9] = [
        "type",
        "subtype",
        "session_id",
        "uuid",
        "tool_use_id",
        "tool_name",
        "decision_reason_type",
        "decision_reason",
        "message",
    ];
    if REQUIRED.iter().any(|key| !fields.contains_key(*key))
        || fields
            .keys()
            .any(|key| !REQUIRED.contains(&key.as_str()) && key != "parent_tool_use_id")
        || !value.get("parent_tool_use_id").is_none_or(Value::is_null)
        || value["decision_reason_type"] != "workingDir"
        || !value["uuid"].as_str().is_some_and(dashed_uuid)
        || value["decision_reason"].as_str().is_none()
        || value["message"].as_str().is_none()
    {
        return Err(BackendError::Shape);
    }
    for key in ["session_id", "tool_use_id", "tool_name"] {
        if !value[key]
            .as_str()
            .is_some_and(|text| normalize::valid_string(text, limits))
        {
            return Err(BackendError::Shape);
        }
    }
    Ok(value["tool_use_id"].as_str())
}
