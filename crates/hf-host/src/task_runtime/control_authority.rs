//! Mutation caller refusals before any target lookup.
use hf_application::ctl::task_control::ControlFailure;
const STALE: &str =
    "unset stale HARFLOW_TASK_ID, PB_TASK_ID, HARFLOW_DEPTH and PB_DEPTH in a human shell";
pub(super) fn marker_refusal() -> Option<String> {
    let current = std::env::var_os("HARFLOW_TASK_ID");
    let legacy = std::env::var_os("PB_TASK_ID");
    for key in ["HARFLOW_DEPTH", "PB_DEPTH"] {
        if let Some(value) = std::env::var_os(key) {
            let valid = value.to_str().is_some_and(|value| {
                !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
            });
            if !valid {
                return Some(format!("{key} is malformed; {STALE}"));
            }
        }
    }
    if !super::dispatch_policy::worker_marked() {
        return None;
    }
    if current.as_ref().is_none_or(|value| value.is_empty())
        || legacy
            .as_ref()
            .is_some_and(|value| Some(value) != current.as_ref())
    {
        return Some(format!(
            "Foreign or conflicting HARFLOW_TASK_ID/PB_TASK_ID; {STALE}"
        ));
    }
    if let Some(value) = &current {
        let raw = value.to_string_lossy();
        if hf_domain::task_read::TaskId::new(raw.to_string()).is_err() {
            return Some(format!(
                "not a valid task id: {}",
                hf_domain::ctl::text::py_repr(&raw)
            ));
        }
    }
    Some(format!(
        "HARFLOW_TASK_ID/PB_TASK_ID parent is missing or unconfirmed; {STALE}"
    ))
}
pub(super) fn observation_failure(error: std::io::Error) -> ControlFailure {
    ControlFailure::Refused(format!("Caller authority cannot be established: {error}"))
}
pub(super) fn unconfirmed() -> ControlFailure {
    ControlFailure::Refused(
        "Caller authority cannot be established: caller observation incomplete or changed".into(),
    )
}
pub(super) fn agent() -> ControlFailure {
    ControlFailure::Refused("Cannot establish workflow ownership safely".into())
}
pub(super) fn inventory_failure(_error: hf_storage::Error) -> ControlFailure {
    ControlFailure::Refused(
        "Caller authority cannot be established: caller inventory is unreadable or incomplete"
            .into(),
    )
}
