//! The worker-marker decision shared by every mutation gate: whether the environment says this
//! process runs inside a Harflow worker, and the refusal text when it does. The environment is
//! a parameter, so the decision is platform-neutral and testable.
use hf_domain::{ctl::text::py_repr, task_read::TaskId};

const STALE: &str =
    "unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";

/// Every variable that marks a worker.
pub const MARKER_KEYS: [&str; 6] = [
    "HARFLOW_TASK_ID",
    "HARFLOW_ROOT_TASK_ID",
    "HARFLOW_DEPTH",
    "PB_TASK_ID",
    "PB_ROOT_TASK_ID",
    "PB_DEPTH",
];

/// The raw bytes of a variable that is set, `None` when it is not. Empty is set.
pub type Lookup<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

/// Whether any marker variable is set.
pub fn worker_marked(env: Lookup<'_>) -> bool {
    MARKER_KEYS.iter().any(|key| env(key).is_some())
}

fn depth_malformed(value: &[u8]) -> bool {
    value.is_empty() || !value.iter().all(u8::is_ascii_digit)
}

/// The refusal for a marked environment, or `None` when no marker is set. A set marker never
/// passes: without a store there is no live parent to confirm.
pub fn refusal(env: Lookup<'_>) -> Option<String> {
    for key in ["HARFLOW_DEPTH", "PB_DEPTH"] {
        if env(key).is_some_and(|value| depth_malformed(&value)) {
            return Some(format!("{key} is malformed; {STALE}"));
        }
    }
    if !worker_marked(env) {
        return None;
    }
    let current = env("HARFLOW_TASK_ID");
    let legacy = env("PB_TASK_ID");
    if current.as_ref().is_none_or(Vec::is_empty)
        || legacy.as_ref().is_some_and(|l| Some(l) != current.as_ref())
    {
        return Some(format!(
            "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; {STALE}"
        ));
    }
    if let Some(value) = &current {
        let raw = String::from_utf8_lossy(value);
        if TaskId::new(raw.to_string()).is_err() {
            return Some(format!("not a valid task id: {}", py_repr(&raw)));
        }
    }
    Some(format!(
        "HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed; {STALE}"
    ))
}

#[cfg(test)]
#[path = "worker_marker_tests.rs"]
mod tests;
