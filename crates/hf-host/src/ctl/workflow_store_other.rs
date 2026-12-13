//! The workflow services of `harflow-ctl` that are unavailable on this platform: saving and
//! deleting wherever the task runtime does not exist, and the reads where the store reads do
//! not exist either.
use super::services::HostServices;
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
use hf_application::workflow::ctl::Validation;
use hf_application::workflow::{catalog::DeleteResult, ctl::CtlFailure, save::SaveExpectations};
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
use hf_domain::workflow::json::Json;
use hf_domain::{ctl::state_root::StateRoot, workflow::json::JsonObject};

fn unavailable<T>(what: &str) -> Result<T, CtlFailure> {
    Err(CtlFailure::Refused(format!(
        "{what} is unavailable on this platform."
    )))
}

#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
pub(super) fn validate(
    _: &HostServices,
    _: &StateRoot,
    _: &Json,
) -> Result<Validation, CtlFailure> {
    unavailable("Workflow validation")
}
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
pub(super) fn list(_: &HostServices, _: &StateRoot) -> Result<Vec<JsonObject>, CtlFailure> {
    unavailable("Workflow listing")
}
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), target_os = "linux")))]
pub(super) fn get(_: &HostServices, _: &StateRoot, _: &str) -> Result<JsonObject, CtlFailure> {
    unavailable("Workflow reading")
}
pub(super) fn save(
    _: &HostServices,
    _: &StateRoot,
    _: &str,
    _: &JsonObject,
    _: &SaveExpectations,
) -> Result<JsonObject, CtlFailure> {
    unavailable("Workflow saving")
}
pub(super) fn delete(_: &HostServices, _: &StateRoot, _: &str) -> Result<DeleteResult, CtlFailure> {
    unavailable("Workflow deletion")
}
