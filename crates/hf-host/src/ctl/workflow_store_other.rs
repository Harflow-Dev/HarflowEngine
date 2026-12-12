//! The store-backed workflow services of `harflow-ctl` where the store reads do not exist.
use super::services::HostServices;
use hf_application::workflow::{
    catalog::DeleteResult,
    ctl::{CtlFailure, Validation},
    save::SaveExpectations,
};
use hf_domain::{
    ctl::state_root::StateRoot,
    workflow::json::{Json, JsonObject},
};

fn unavailable<T>(what: &str) -> Result<T, CtlFailure> {
    Err(CtlFailure::Refused(format!(
        "{what} is unavailable on this platform."
    )))
}

pub(super) fn validate(
    _: &HostServices,
    _: &StateRoot,
    _: &Json,
) -> Result<Validation, CtlFailure> {
    unavailable("Workflow validation")
}
pub(super) fn list(_: &HostServices, _: &StateRoot) -> Result<Vec<JsonObject>, CtlFailure> {
    unavailable("Workflow listing")
}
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
