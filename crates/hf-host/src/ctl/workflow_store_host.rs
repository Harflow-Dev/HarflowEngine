//! The store-backed workflow services of `harflow-ctl` on macOS arm64 and Linux: reads on
//! both, saving and deleting on macOS arm64 only.
use super::services::HostServices;
use hf_application::ctl::task_reads::Reads;
use hf_application::workflow::ctl::{CtlFailure, Validation};
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use hf_application::workflow::{catalog::DeleteResult, save::SaveExpectations};
use hf_domain::{
    ctl::state_root::StateRoot,
    workflow::json::{Json, JsonObject},
};
use hf_host::workflow_catalog as catalog;
use hf_interfaces::ctl::dispatch::CtlServices;

fn reads(services: &HostServices) -> Result<Reads<'_>, CtlFailure> {
    services
        .reads()
        .ok_or_else(|| CtlFailure::Refused("Workflow reads are unavailable.".into()))
}

pub(super) fn validate(
    services: &HostServices,
    root: &StateRoot,
    definition: &Json,
) -> Result<Validation, CtlFailure> {
    catalog::validate(&reads(services)?, root, definition)
}
pub(super) fn list(
    services: &HostServices,
    root: &StateRoot,
) -> Result<Vec<JsonObject>, CtlFailure> {
    catalog::list(&reads(services)?, root)
}
pub(super) fn get(
    services: &HostServices,
    root: &StateRoot,
    name: &str,
) -> Result<JsonObject, CtlFailure> {
    catalog::get(&reads(services)?, root, name)
}
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) fn save(
    _services: &HostServices,
    root: &StateRoot,
    name: &str,
    definition: &JsonObject,
    expected: &SaveExpectations,
) -> Result<JsonObject, CtlFailure> {
    catalog::save(root, name, definition, expected)
}
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) fn delete(
    _services: &HostServices,
    root: &StateRoot,
    name: &str,
) -> Result<DeleteResult, CtlFailure> {
    catalog::delete(root, name)
}
