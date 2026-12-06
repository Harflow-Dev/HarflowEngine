//! Exact guarded stop response and bounded measured thinking metadata.
use super::{Limits, background, normalize};
use hf_domain::backend::BackendError;
use serde_json::Value;
pub(super) fn response(v: &Value, limits: Limits) -> Result<Option<String>, BackendError> {
    if v["type"] != "control_response" {
        return Ok(None);
    }
    let root = v.as_object().ok_or(BackendError::Shape)?;
    let reply = v["response"].as_object().ok_or(BackendError::Shape)?;
    if root.len() != 2
        || reply.len() != 3
        || v["response"]["subtype"] != "success"
        || v["response"]["response"]
            .as_object()
            .is_none_or(|o| !o.is_empty())
    {
        return Err(BackendError::Shape);
    }
    background::identifier(&v["response"], "request_id", limits).map(Some)
}
pub(super) fn thinking(v: &Value, session: &str, limits: Limits) -> Result<bool, BackendError> {
    if v["type"] != "system" || v["subtype"] != "thinking_tokens" {
        return Ok(false);
    }
    normalize::reject_effects(v)?;
    if background::identifier(v, "session_id", limits)? != session {
        return Err(BackendError::Session);
    }
    background::root_parent(v, limits)?;
    for name in ["estimated_tokens", "estimated_tokens_delta"] {
        if v[name].as_u64().is_none_or(|n| n > 1_000_000_000) {
            return Err(BackendError::Budget);
        }
    }
    Ok(true)
}
