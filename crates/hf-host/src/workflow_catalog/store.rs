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
use hf_storage::{DefinitionReadRows, DefinitionRows, Put};
use std::cell::RefCell;

/// Why a port call failed in a way its error type cannot carry: the storage error itself,
/// or a name that conflicts by case.
#[derive(Debug)]
pub(super) enum Cause {
    Storage(hf_storage::Error),
    Conflict { name: String, stored: String },
}

/// The first cause recorded by the ports of one transaction.
#[derive(Default)]
pub(super) struct Slot(RefCell<Option<Cause>>);

impl Slot {
    pub(super) fn take(&self) -> Option<Cause> {
        self.0.borrow_mut().take()
    }

    fn record(&self, cause: Cause) -> DocumentRefusal {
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

    fn storage(&self, error: hf_storage::Error) -> DocumentRefusal {
        self.record(Cause::Storage(error))
    }
}

fn decode_rows(
    rows: Vec<hf_storage::StoredDefinition>,
) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
    rows.into_iter()
        .map(|row| documents::decode(&row.name, &row.document))
        .collect()
}

fn refused_name(name: &str, reason: DocumentReason) -> DocumentRefusal {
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

/// A write transaction as a definition store: `begin`, `list`, `replace` and `remove` all
/// run in the one immediate transaction the rows belong to.
pub(super) struct WriteStore<'a, 'r> {
    rows: RefCell<&'a mut DefinitionRows<'r>>,
    slot: &'a Slot,
}

impl<'a, 'r> WriteStore<'a, 'r> {
    pub(super) fn new(rows: &'a mut DefinitionRows<'r>, slot: &'a Slot) -> Self {
        Self {
            rows: RefCell::new(rows),
            slot,
        }
    }

    fn read(&self, name: &str) -> Result<Option<StoredDefinition>, DocumentRefusal> {
        match self.rows.borrow().get(name) {
            Ok(Some(bytes)) => documents::decode(name, &bytes).map(Some),
            Ok(None) => Ok(None),
            Err(error) => Err(self.slot.storage(error)),
        }
    }

    fn all(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
        let rows = self.rows.borrow().list();
        decode_rows(rows.map_err(|error| self.slot.storage(error))?)
    }
}

impl DefinitionStore for WriteStore<'_, '_> {
    type Txn<'x>
        = WriteTxn<'x>
    where
        Self: 'x;

    fn get(&self, name: &str) -> Result<Option<StoredDefinition>, DocumentRefusal> {
        self.read(name)
    }

    fn list(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
        self.all()
    }

    fn begin(&self, name: &str) -> Result<WriteTxn<'_>, DocumentRefusal> {
        Ok(WriteTxn {
            current: self.read(name)?,
            store: self,
            name: name.to_string(),
        })
    }
}

pub(super) struct WriteTxn<'x> {
    store: &'x dyn Writer,
    name: String,
    current: Option<StoredDefinition>,
}

/// The write calls a transaction makes back into its store.
trait Writer {
    fn all(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal>;
    fn put(&self, name: &str, definition: &JsonObject) -> Result<(), DocumentRefusal>;
    fn delete(&self, name: &str) -> Result<(), DocumentRefusal>;
}

impl Writer for WriteStore<'_, '_> {
    fn all(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
        WriteStore::all(self)
    }

    fn put(&self, name: &str, definition: &JsonObject) -> Result<(), DocumentRefusal> {
        // Refused before writing when the document would not read back.
        let bytes = documents::read_back(name, definition)?;
        match self.rows.borrow_mut().put(name, &bytes) {
            Ok(Put::Inserted | Put::Replaced) => Ok(()),
            Ok(Put::CaseConflict { stored }) => Err(self.slot.record(Cause::Conflict {
                name: name.to_string(),
                stored,
            })),
            Err(error) => Err(self.slot.storage(error)),
        }
    }

    fn delete(&self, name: &str) -> Result<(), DocumentRefusal> {
        match self.rows.borrow_mut().delete(name) {
            Ok(true) => Ok(()),
            Ok(false) => Err(refused_name(
                name,
                DocumentReason::Os("Definition source changed".to_string()),
            )),
            Err(error) => Err(self.slot.storage(error)),
        }
    }
}

impl DefinitionTxn for WriteTxn<'_> {
    fn current(&self) -> Option<&StoredDefinition> {
        self.current.as_ref()
    }

    fn list(&self) -> Result<Vec<StoredDefinition>, DocumentRefusal> {
        self.store.all()
    }

    fn replace(self, definition: &JsonObject) -> Result<(), DocumentRefusal> {
        self.store.put(&self.name, definition)
    }

    fn remove(self) -> Result<(), DocumentRefusal> {
        self.store.delete(&self.name)
    }
}

/// Maps a recorded cause, when there is one, to the failure it stands for.
pub(super) fn resolve(slot: &Slot, otherwise: CtlFailure) -> CtlFailure {
    match slot.take() {
        Some(Cause::Storage(error)) => super::failure::storage(&error),
        Some(Cause::Conflict { name, stored }) => CtlFailure::CaseConflict { name, stored },
        None => otherwise,
    }
}
