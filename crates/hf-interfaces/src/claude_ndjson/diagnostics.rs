//! Usage-limit diagnostics from JSON stream lines.
//! Evidence: HarflowMCP 3ce4b9d backends/workflow_diagnostics.py:114-150 (`usage_limit`, claude).
use crate::py_json::py_number;
use hf_domain::{
    stream_observation::{DiagnosticSource, FailureDiagnostic, JsonText, ResetAt},
    usage_limit::{OUTAGE_STATUSES, USAGE_CODES, USAGE_LIMIT_REASON, valid_reset_text},
};
use serde_json::Value;

/// `valid_reset_value`: a finite int or float, or a valid ISO-8601 offset timestamp.
fn reset_at(value: &Value) -> Option<ResetAt> {
    match value {
        Value::Number(n) => n
            .as_f64()
            .filter(|f| f.is_finite())
            .map(|_| ResetAt::Number(JsonText(py_number(n)))),
        Value::String(s) if valid_reset_text(s) => Some(ResetAt::Text(s.clone())),
        _ => None,
    }
}
fn diagnostic(source: &'static str, reset: Option<ResetAt>) -> FailureDiagnostic {
    FailureDiagnostic {
        category: "usage_limit",
        reason: USAGE_LIMIT_REASON,
        source: DiagnosticSource::Stream(source),
        reset_at: reset,
    }
}
/// `type(value) is int`: a JSON integer, never a bool or a float.
fn status(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}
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
    let data = error.get("data").and_then(Value::as_object);
    let statuses = [
        error.get("status"),
        error.get("status_code"),
        error.get("statusCode"),
        data.and_then(|d| d.get("statusCode")),
    ]
    .map(|v| v.and_then(status));
    if statuses
        .iter()
        .flatten()
        .any(|s| (400..500).contains(s) && *s != 429 || OUTAGE_STATUSES.contains(s))
    {
        return None;
    }
    let coded = ["type", "code", "name"]
        .iter()
        .filter_map(|k| error.get(*k).and_then(Value::as_str))
        .any(|s| USAGE_CODES.contains(&s));
    if !coded {
        return None;
    }
    let reset = error
        .get("reset_at")
        .or_else(|| data.and_then(|d| d.get("reset_at")));
    Some(diagnostic("stream:error", reset.and_then(reset_at)))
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
