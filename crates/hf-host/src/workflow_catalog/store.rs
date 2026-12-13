//! The definition ports over the rows of one read or write transaction.
use super::documents;
use hf_application::workflow::{
    ctl::CtlFailure,
    ports::{DefinitionStore, DefinitionTxn, StoredDefinition},
};
use hf_domain::workflow::{
    json::JsonObject,
    refusal::{DocumentCode, DocumentReason, DocumentRefusal},
};
use hf_storage::DefinitionReadRows;
use std::cell::RefCell;

/// Why a port call failed in a way its error type cannot carry: the storage error itself,
/// or a name that conflicts by case.
#[derive(Debug)]
pub(super) enum Cause {
    Storage(hf_storage::Error),
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    Conflict {
        name: String,
        stored: String,
    },
}

/// The first cause recorded by the ports of one transaction.
#[derive(Default)]
pub(super) struct Slot(RefCell<Option<Cause>>);

impl Slot {
    pub(super) fn take(&self) -> Option<Cause> {
        self.0.borrow_mut().take()
    }

    pub(super) fn record(&self, cause: Cause) -> DocumentRefusal {
        let mut slot = self.0.borrow_mut();
        if slot.is_none() {
            *slot = Some(cause);
        }
        // The text is never shown: the cause replaces this refusal.
        DocumentRefusal {
            name: "*".to_string(),
            code: DocumentCode::Unavailable,
            reason: DocumentReason::Os("The workflow catalog cannot be used".to_string()),
        }
    }

    pub(super) fn storage(&self, error: hf_storage::Error) -> DocumentRefusal {
        self.record(Cause::Storage(error))
    }
}

pub(super) fn decode_rows(
    rows: Vec<hf_storage::StoredDefinition>,
) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
    rows.into_iter()
        .map(|row| documents::decode(&row.name, &row.document))
        .collect()
}

pub(super) fn refused_name(name: &str, reason: DocumentReason) -> DocumentRefusal {
    DocumentRefusal {
        name: name.to_string(),
        code: DocumentCode::Incompatible,
        reason,
    }
}

/// A read transaction as a definition store; it cannot begin a write.
pub(super) struct ReadStore<'a> {
    rows: &'a DefinitionReadRows<'a>,
    slot: &'a Slot,
}

impl<'a> ReadStore<'a> {
    pub(super) fn new(rows: &'a DefinitionReadRows<'a>, slot: &'a Slot) -> Self {
        Self { rows, slot }
    }
}

impl DefinitionStore for ReadStore<'_> {
    type Txn<'x>
        = ReadTxn
    where
        Self: 'x;

    fn get(&self, name: &str) -> Result<Option<StoredDefinition>, DocumentRefusal> {
        match self.rows.get(name) {
            Ok(Some(bytes)) => documents::decode(name, &bytes).map(Some),
            Ok(None) => Ok(None),
            Err(error) => Err(self.slot.storage(error)),
        }
    }

    fn list(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
        decode_rows(self.rows.list().map_err(|error| self.slot.storage(error))?)
    }

    fn begin(&self, _name: &str) -> Result<ReadTxn, DocumentRefusal> {
        Err(self.slot.storage(hf_storage::Error::Incompatible))
    }
}

pub(super) struct ReadTxn;

impl DefinitionTxn for ReadTxn {
    fn current(&self) -> Option<&StoredDefinition> {
        None
    }
    fn list(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
        Ok(Vec::new())
    }
    fn replace(self, _definition: &JsonObject) -> Result<(), DocumentRefusal> {
        Err(read_only())
    }
    fn remove(self) -> Result<(), DocumentRefusal> {
        Err(read_only())
    }
}

fn read_only() -> DocumentRefusal {
    refused_name(
        "*",
        DocumentReason::Os("The workflow catalog is read-only here".to_string()),
    )
}

/// Maps a recorded cause, when there is one, to the failure it stands for.
pub(super) fn resolve(slot: &Slot, otherwise: CtlFailure) -> CtlFailure {
    match slot.take() {
        Some(Cause::Storage(error)) => super::failure::storage(&error),
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        Some(Cause::Conflict { name, stored }) => CtlFailure::CaseConflict { name, stored },
        None => otherwise,
    }
}
