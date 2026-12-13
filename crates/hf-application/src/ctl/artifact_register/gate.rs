//! The generic marker gate every mutation passes (`caller_policy.require_mutation`): it reads
//! the four signal variables only. `HARFLOW_ROOT_TASK_ID` is not a signal here; a root-only
//! marker passes the gate and is judged by the caller resolution.
use hf_domain::{
    ctl::{caller::MARKER_KEYS, text::py_repr},
    task_read::TaskId,
};

pub const STALE: &str =
    "unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
pub const PARENT_MISSING: &str = "HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed; unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
const MISMATCH: &str = "HARFLOW_TASK_ID/PB_TASK_ID does not match the confirmed live caller; unset stale worker variables in a human shell";

/// Whether any signal variable is set (even empty), after the depth and id checks.
pub(super) fn signals(env: &dyn Fn(&str) -> Option<String>) -> Result<bool, String> {
    let current = env("HARFLOW_TASK_ID");
    let legacy = env("PB_TASK_ID");
    let present = MARKER_KEYS.iter().any(|key| env(key).is_some());
    for key in ["HARFLOW_DEPTH", "PB_DEPTH"] {
        if let Some(raw) = env(key)
            && (raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Err(format!("{key} is malformed; {STALE}"));
        }
    }
    if !present {
        return Ok(false);
    }
    let current = current.unwrap_or_default();
    if current.is_empty() || legacy.is_some_and(|legacy| legacy != current) {
        return Err(format!(
            "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; {STALE}"
        ));
    }
    if TaskId::new(current.clone()).is_err() {
        return Err(format!("not a valid task id: {}", py_repr(&current)));
    }
    Ok(true)
}

/// With a signal present, a live related task must be confirmed and must be the one named.
pub(super) fn confirm(loose: Option<&TaskId>, named: Option<&str>) -> Result<(), String> {
    match loose {
        None => Err(PARENT_MISSING.to_owned()),
        Some(task) if Some(task.as_str()) != named => Err(MISMATCH.to_owned()),
        Some(_) => Ok(()),
    }
}
