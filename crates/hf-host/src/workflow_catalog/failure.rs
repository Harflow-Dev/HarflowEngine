//! Mapping of storage and control failures to the ctl failure vocabulary.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use hf_application::ctl::task_control::ControlFailure;
use hf_application::ctl::task_reads::ReadError;
use hf_application::workflow::ctl::CtlFailure;

/// A storage error as the failure it stands for. The catalog bound and an unknown commit
/// outcome are named explicitly; everything else follows the store read mapping.
pub(super) fn storage(error: &hf_storage::Error) -> CtlFailure {
    match error {
        hf_storage::Error::CatalogLimitExceeded {
            max_definitions,
            max_bytes,
        } => CtlFailure::CatalogLimit {
            max_definitions: *max_definitions,
            max_bytes: *max_bytes,
        },
        hf_storage::Error::CommitOutcomeUnknown => CtlFailure::Unknown(
            "Workflow definition commit outcome is unknown. Read the definition before retrying."
                .to_string(),
        ),
        other => CtlFailure::Read(ReadError::Store(hf_storage::store_failure(other))),
    }
}

/// Failures of the authority and open steps of a mutation.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) fn control(failure: ControlFailure) -> CtlFailure {
    match failure {
        ControlFailure::Refused(message) | ControlFailure::InvalidParams(message) => {
            CtlFailure::Refused(message)
        }
        ControlFailure::Read(error) => CtlFailure::Read(error),
        ControlFailure::Unknown(message) => CtlFailure::Unknown(message),
    }
}

#[cfg(test)]
mod tests {
    use super::storage;
    use hf_application::ctl::task_reads::{ReadError, StoreFailure};
    use hf_application::workflow::ctl::CtlFailure;

    #[test]
    fn an_unknown_commit_outcome_is_the_unknown_failure() {
        assert!(matches!(
            storage(&hf_storage::Error::CommitOutcomeUnknown),
            CtlFailure::Unknown(_)
        ));
    }

    #[test]
    fn the_catalog_bound_is_named_explicitly() {
        assert_eq!(
            storage(&hf_storage::Error::CatalogLimitExceeded {
                max_definitions: 3,
                max_bytes: 4
            }),
            CtlFailure::CatalogLimit {
                max_definitions: 3,
                max_bytes: 4
            }
        );
    }

    #[test]
    fn busy_and_generic_errors_follow_the_store_read_mapping() {
        assert_eq!(
            storage(&hf_storage::Error::Busy),
            CtlFailure::Read(ReadError::Store(StoreFailure::Busy))
        );
        assert!(matches!(
            storage(&hf_storage::Error::Fenced),
            CtlFailure::Read(ReadError::Store(StoreFailure::Incompatible { .. }))
        ));
    }
}
