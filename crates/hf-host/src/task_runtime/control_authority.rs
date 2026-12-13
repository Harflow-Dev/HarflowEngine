//! Mutation caller refusals before any target lookup.
use hf_application::ctl::task_control::ControlFailure;
pub(super) fn marker_refusal() -> Option<String> {
    hf_application::worker_marker::refusal(&|key| {
        std::env::var_os(key).map(|value| value.as_encoded_bytes().to_vec())
    })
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
