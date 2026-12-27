//! Usage-limit diagnostics from JSON stream lines.
//! Evidence: HarflowMCP 3ce4b9d backends/workflow_diagnostics.py:114-150 (`usage_limit`).
use crate::py_json::py_number;
use hf_domain::{
    stream_observation::{DiagnosticSource, FailureDiagnostic, JsonText, ResetAt},
    usage_limit::{OUTAGE_STATUSES, USAGE_CODES, USAGE_LIMIT_REASON, valid_reset_text},
};
use serde_json::Value;

/// `valid_reset_value`: a finite int or float, or a valid ISO-8601 offset timestamp.
pub(crate) fn reset_at(value: &Value) -> Option<ResetAt> {
    match value {
        Value::Number(n) => n
            .as_f64()
            .filter(|f| f.is_finite())
            .map(|_| ResetAt::Number(JsonText(py_number(n)))),
        Value::String(s) if valid_reset_text(s) => Some(ResetAt::Text(s.clone())),
        _ => None,
    }
}
pub(crate) fn diagnostic(source: &'static str, reset: Option<ResetAt>) -> FailureDiagnostic {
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
pub(crate) fn error_envelope(
    error: &serde_json::Map<String, Value>,
    source: &'static str,
    code_override: Option<&Value>,
) -> Option<FailureDiagnostic> {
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
        .filter_map(|k| {
            (if *k == "code" {
                code_override.or_else(|| error.get(*k))
            } else {
                error.get(*k)
            })
            .and_then(Value::as_str)
        })
        .any(|s| USAGE_CODES.contains(&s));
    if !coded {
        return None;
    }
    let reset = error
        .get("reset_at")
        .or_else(|| data.and_then(|d| d.get("reset_at")));
    Some(diagnostic(source, reset.and_then(reset_at)))
}
