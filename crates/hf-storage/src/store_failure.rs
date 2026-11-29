//! The failure a ctl read reports for a store error: the one mapping of the read path, shared
//! by the snapshot reads and the task-list watch so their `state_incompatible` envelopes agree.
use crate::{Error, ReadRefusal};
use hf_application::ctl::task_reads::StoreFailure;
use hf_domain::ctl::inspect::{InspectReason, InspectStatus};

fn incompatible(reason: InspectReason, message: String) -> StoreFailure {
    StoreFailure::Incompatible { reason, message }
}

fn standard(reason: InspectReason) -> StoreFailure {
    incompatible(reason, reason.message(InspectStatus::Incompatible))
}

/// Query errors are matched before the session's refusal table, whose default row would
/// otherwise swallow them.
pub fn store_failure(error: &Error) -> StoreFailure {
    use InspectReason::{
        ForeignStore, InfrastructureUnavailable, InvalidMarker, NewerStore, RecoveryInterrupted,
        UnsupportedLayout,
    };
    match error {
        Error::DeadlineExceeded | Error::Busy => return StoreFailure::Busy,
        Error::LimitExceeded
        | Error::MalformedRow
        | Error::TaskReadUnavailable
        | Error::InvalidTaskQuery
        | Error::StaleTaskCursor
        | Error::InvalidEventQuery
        | Error::EventReadUnavailable => {
            return incompatible(
                InfrastructureUnavailable,
                "Task history cannot be read".to_string(),
            );
        }
        _ => {}
    }
    match ReadRefusal::from(error) {
        ReadRefusal::Busy => StoreFailure::Busy,
        ReadRefusal::WalMissing => incompatible(
            InfrastructureUnavailable,
            "write-ahead log missing; the history cannot be trusted".to_string(),
        ),
        ReadRefusal::Unavailable { file } => {
            incompatible(InfrastructureUnavailable, format!("{file} cannot be read"))
        }
        ReadRefusal::Corrupt { message } | ReadRefusal::Other { message } => {
            incompatible(InfrastructureUnavailable, message)
        }
        ReadRefusal::InvalidMarker => standard(InvalidMarker),
        ReadRefusal::ForeignStore => standard(ForeignStore),
        ReadRefusal::UnsupportedLayout => standard(UnsupportedLayout),
        ReadRefusal::FutureSchema => standard(NewerStore),
        ReadRefusal::NonemptyJournal => standard(InfrastructureUnavailable),
        ReadRefusal::Replaced => incompatible(
            InfrastructureUnavailable,
            "the store was replaced during the read; retry".to_string(),
        ),
        ReadRefusal::Fenced => incompatible(
            InfrastructureUnavailable,
            "store verification failed; the history cannot be trusted".to_string(),
        ),
        ReadRefusal::CommitLost => incompatible(
            InfrastructureUnavailable,
            "acknowledged commits are missing; the history cannot be trusted".to_string(),
        ),
        ReadRefusal::RecoveryInterrupted => standard(RecoveryInterrupted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::ffi;

    fn sqlite(code: i32) -> Error {
        Error::Sqlite(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None))
    }

    fn standard_for(error: &Error, reason: InspectReason) {
        assert_eq!(store_failure(error), standard(reason), "{error:?}");
    }

    #[test]
    fn contention_including_raw_sqlite_busy_and_locked_is_busy() {
        for error in [
            Error::Busy,
            Error::DeadlineExceeded,
            sqlite(ffi::SQLITE_BUSY),
            sqlite(ffi::SQLITE_LOCKED),
        ] {
            assert_eq!(store_failure(&error), StoreFailure::Busy, "{error:?}");
        }
    }

    #[test]
    fn store_refusals_keep_their_reasons_and_messages() {
        standard_for(&Error::FutureSchema, InspectReason::NewerStore);
        standard_for(&Error::ForeignStore, InspectReason::ForeignStore);
        standard_for(&Error::UnsupportedLayout, InspectReason::UnsupportedLayout);
        standard_for(&Error::Incompatible, InspectReason::InvalidMarker);
        standard_for(
            &Error::RecoveryInterrupted,
            InspectReason::RecoveryInterrupted,
        );
        assert_eq!(
            store_failure(&Error::WalMissing),
            incompatible(
                InspectReason::InfrastructureUnavailable,
                "write-ahead log missing; the history cannot be trusted".to_owned()
            )
        );
        assert_eq!(
            store_failure(&Error::ReadUnavailable("store.fence")),
            incompatible(
                InspectReason::InfrastructureUnavailable,
                "store.fence cannot be read".to_owned()
            )
        );
    }
}
