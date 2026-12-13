//! The definition store over the rows of one write transaction.
use super::{
    documents,
    store::{Cause, Slot, decode_rows, refused_name},
};
use hf_application::workflow::ports::{DefinitionStore, DefinitionTxn, StoredDefinition};
use hf_domain::workflow::{
    json::JsonObject,
    refusal::{DocumentReason, DocumentRefusal},
};
use hf_storage::{DefinitionRows, Put};
use std::cell::RefCell;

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
