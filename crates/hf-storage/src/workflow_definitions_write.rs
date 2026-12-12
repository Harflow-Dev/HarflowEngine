//! Write rows and the store and session entry points of the workflow definition catalog.
use crate::{
    Error, Result, Store, connection,
    workflow_definitions::{
        CatalogTotals, Change, DefinitionReadRows, Put, StoredDefinition, View, limit_error, over,
    },
    write_tx::{Publish, Stage},
};
use rusqlite::{Transaction, params};
use std::time::Instant;

/// The definitions inside one immediate write transaction.
pub struct DefinitionRows<'a> {
    view: View<'a>,
    tx: &'a Transaction<'a>,
}

impl<'a> DefinitionRows<'a> {
    fn new(tx: &'a Transaction<'a>, deadline: Instant) -> Self {
        Self {
            view: View { db: tx, deadline },
            tx,
        }
    }
    /// The document stored under exactly this name; a different case is absent.
    pub fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        self.view.get(name)
    }
    /// The stored name that equals `name` under ASCII case folding.
    pub fn find(&self, name: &str) -> Result<Option<String>> {
        self.view.find(name)
    }
    /// Every definition sorted by the bytes of `name + ".json"`, within the catalog bound.
    pub fn list(&self) -> Result<Vec<StoredDefinition>> {
        self.view.list()
    }
    pub fn totals(&self) -> Result<CatalogTotals> {
        self.view.totals()
    }
    /// Inserts or replaces the document stored under exactly `name`. Refuses before writing
    /// when a stored name differs only by case, or when the projected count or bytes would
    /// cross the catalog bound.
    pub fn put(&mut self, name: &str, document: &[u8]) -> Result<Put> {
        let stored = self.find(name)?;
        if let Some(stored) = stored.filter(|stored| stored != name) {
            return Ok(Put::CaseConflict { stored });
        }
        let previous = self.view.length(name)?;
        let totals = self.totals()?;
        let added = u64::try_from(document.len()).map_err(|_| limit_error())?;
        let removed = previous.unwrap_or(0);
        let count = totals.count.saturating_add(u64::from(previous.is_none()));
        let bytes = totals.bytes.saturating_sub(removed).saturating_add(added);
        if over(count, bytes) {
            return Err(limit_error());
        }
        connection::timeout(self.tx, self.view.deadline)?;
        self.tx.execute(
            "INSERT INTO workflow_definitions(name, document) VALUES(?1, ?2)
             ON CONFLICT(name) DO UPDATE SET document=excluded.document",
            params![name, document],
        )?;
        Ok(if previous.is_some() {
            Put::Replaced
        } else {
            Put::Inserted
        })
    }
    /// Removes the row stored under exactly `name`; a different case leaves it intact.
    pub fn delete(&mut self, name: &str) -> Result<bool> {
        connection::timeout(self.tx, self.view.deadline)?;
        let removed = self.tx.execute(
            "DELETE FROM workflow_definitions WHERE name=?1 AND name=?1 COLLATE BINARY",
            [name],
        )?;
        Ok(removed > 0)
    }
}

impl Store {
    /// Runs `action` in one immediate transaction over the single commit path. `Changed`
    /// commits; `Unchanged` and an `Err` from the closure roll back and commit nothing. A
    /// failed commit is `CommitOutcomeUnknown` and is never retried.
    pub fn workflow_definitions_write<R, E>(
        &self,
        deadline: Instant,
        action: impl FnOnce(&mut DefinitionRows<'_>) -> std::result::Result<Change<R>, E>,
    ) -> Result<std::result::Result<R, E>> {
        let mut outcome = None;
        self.write_unless(
            deadline,
            Publish::Nothing,
            Some(Stage::WORKFLOW_DEFINITIONS),
            |tx| {
                let mut rows = DefinitionRows::new(tx, deadline);
                Ok(match action(&mut rows) {
                    Ok(Change::Changed(value)) => {
                        outcome = Some(Ok(value));
                        Some(())
                    }
                    Ok(Change::Unchanged(value)) => {
                        outcome = Some(Ok(value));
                        None
                    }
                    Err(error) => {
                        outcome = Some(Err(error));
                        None
                    }
                })
            },
        )?;
        outcome.ok_or(Error::Incompatible)
    }
}

impl crate::ReadSession {
    /// Runs `action` in one read transaction over the stored definitions, with the same
    /// identity checks as `snapshot`.
    pub fn workflow_definitions<T>(
        &self,
        deadline: Instant,
        action: impl FnOnce(&DefinitionReadRows<'_>) -> Result<T>,
    ) -> Result<T> {
        self.read(deadline, |_, db| {
            action(&DefinitionReadRows::new(db, deadline))
        })
    }
}
