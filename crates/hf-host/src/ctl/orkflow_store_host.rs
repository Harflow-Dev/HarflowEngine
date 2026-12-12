//! The store-backed workflow services of `harflow-ctl` where the store reads do not exist.
use super::workflow_services::*;

fn unavailable<T>(what: &str) -> Result<T, CtlFailure> {
    Err(CtlFailure::Refused(format!(
        "{what} is unavailable on this platform."
    )))
}

pub(in super::super) fn validate(
    _: &HostServices,
    _: &StateRoot,
    _: &Json,
) -> Result<Validation, CtlFailure> {
    unavailable("Workflow validation")
}
pub(in super::super) fn list(
    _: &HostServices,
    _: &StateRoot,
) -> Result<Vec<JsonObject>, CtlFailure> {
    unavailable("Workflow listing")
}
pub(in super::super) fn get(
    _: &HostServices,
    _: &StateRoot,
    _: &str,
) -> Result<JsonObject, CtlFailure> {
    unavailable("Workflow reading")
}
pub(in super::super) fn save(
    _: &HostServices,
    _: &StateRoot,
    _: &str,
    _: &JsonObject,
    _: &SaveExpectations,
) -> Result<JsonObject, CtlFailure> {
    unavailable("Workflow saving")
}
pub(in super::super) fn delete(
    _: &HostServices,
    _: &StateRoot,
    _: &str,
) -> Result<DeleteResult, CtlFailure> {
    unavailable("Workflow deletion")
}
