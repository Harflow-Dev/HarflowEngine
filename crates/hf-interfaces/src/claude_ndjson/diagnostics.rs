//! Claude usage-limit events, on top of the shared error envelope.
//! Evidence: HarflowMCP 3ce4b9d backends/workflow_diagnostics.py:114-150 (`usage_limit`, claude).
use crate::stream_diagnostics::{diagnostic, error_envelope, reset_at};
use hf_domain::stream_observation::FailureDiagnostic;
use serde_json::Value;

pub(super) fn usage_limit(event: &Value) -> Option<FailureDiagnostic> {
    let kind = event["type"].as_str()?;
    if kind == "rate_limit_event" {
        let info = event["rate_limit_info"].as_object()?;
        if info.get("status").and_then(Value::as_str) != Some("rejected") {
            return None;
        }
        let reset = info.get("resetsAt").and_then(reset_at);
        return Some(diagnostic("stream:rate_limit_event", reset));
    }
    if kind != "error" {
        return None;
    }
    let error = event["error"].as_object()?;
    error_envelope(error, "stream:error", None)
}

/// Recognizes a positive root quota on a line already admitted by the strict host.
pub fn root_rate_limit_diagnostic(raw: &[u8]) -> Option<FailureDiagnostic> {
    if raw.len() > super::STRICT_WIRE_LINE_LIMIT {
        return None;
    }
    let value = super::json::parse(raw, super::Limits::default()).ok()?;
    if value["type"] != "rate_limit_event"
        || value
            .get("parent_tool_use_id")
            .is_some_and(|p| !p.is_null())
    {
        return None;
    }
    usage_limit(&value)
}

/// Positive-only ordinary production exception; absent and explicit null sessions differ.
pub(super) fn root_quota_error(
    value: &Value,
    limits: super::Limits,
) -> Result<Option<(FailureDiagnostic, Option<String>)>, hf_domain::backend::BackendError> {
    use hf_domain::backend::BackendError;
    if value["type"] != "error" {
        return Ok(None);
    }
    super::normalize::reject_effects(value)?;
    if value
        .get("parent_tool_use_id")
        .is_some_and(|p| !p.is_null())
    {
        return Err(BackendError::Shape);
    }
    let session = match value.get("session_id") {
        None => None,
        Some(Value::String(s)) if super::normalize::valid_string(s, limits) => Some(s.clone()),
        _ => return Err(BackendError::Shape),
    };
    Ok(usage_limit(value).map(|diagnostic| (diagnostic, session)))
}
