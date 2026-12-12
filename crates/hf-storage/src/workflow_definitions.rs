//! Stored workflow definitions: one opaque document per case-folded name.
//!
//! The store keeps and returns bytes only; envelope decoding and qualification belong to
//! callers. Names are unique under ASCII case folding (`COLLATE NOCASE`); exact lookups
//! compare bytes. Every catalog read and every write is bounded by a catalog size limit,
//! checked in the same transaction before rows are loaded or written.
use crate::{Error, Result, connection};
use rusqlite::{Connection, OptionalExtension};
use std::time::Instant;

pub(crate) const SCHEMA: &str = "CREATE TABLE workflow_definitions(
 name TEXT PRIMARY KEY COLLATE NOCASE NOT NULL CHECK(length(name) BETWEEN 1 AND 100),
 document BLOB NOT NULL) WITHOUT ROWID;";

/// Most definitions one catalog read or write may involve.
pub const MAX_CATALOG_DEFINITIONS: u64 = 10_000;
/// Most document bytes one catalog read or write may involve.
pub const MAX_CATALOG_BYTES: u64 = 256 * 1024 * 1024;

/// Row count and total document bytes of the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CatalogTotals {
    pub count: u64,
    pub bytes: u64,
}

/// One stored definition: its exact name and document bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredDefinition {
    pub name: String,
    pub document: Vec<u8>,
}

/// What a write closure reports: a change commits, no change rolls back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change<R> {
    Changed(R),
    Unchanged(R),
}

/// The result of `DefinitionRows::put`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub enum Put {
    Inserted,
    Replaced,
    /// A stored name differs from the requested one only by case; nothing was written.
    CaseConflict {
        stored: String,
    },
}

pub(crate) fn limit_error() -> Error {
    Error::CatalogLimitExceeded {
        max_definitions: MAX_CATALOG_DEFINITIONS,
        max_bytes: MAX_CATALOG_BYTES,
    }
}

pub(crate) fn over(count: u64, bytes: u64) -> bool {
    count > MAX_CATALOG_DEFINITIONS || bytes > MAX_CATALOG_BYTES
}

/// Read access shared by the read session and the write transaction.
pub(crate) struct View<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) deadline: Instant,
}

impl View<'_> {
    pub(crate) fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        connection::timeout(self.db, self.deadline)?;
        // The NOCASE term lets the primary-key index narrow the scan; the binary term decides.
        Ok(self
            .db
            .query_row(
                "SELECT document FROM workflow_definitions WHERE name=?1 AND name=?1 COLLATE BINARY",
                [name],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Byte length of the document stored under exactly this name, without loading it.
    pub(crate) fn length(&self, name: &str) -> Result<Option<u64>> {
        connection::timeout(self.db, self.deadline)?;
        let length: Option<i64> = self
            .db
            .query_row(
                "SELECT length(document) FROM workflow_definitions WHERE name=?1 AND name=?1 COLLATE BINARY",
                [name],
                |row| row.get(0),
            )
            .optional()?;
        length
            .map(|length| u64::try_from(length).map_err(|_| Error::MalformedRow))
            .transpose()
    }

    pub(crate) fn find(&self, name: &str) -> Result<Option<String>> {
        connection::timeout(self.db, self.deadline)?;
        Ok(self
            .db
            .query_row(
                "SELECT name FROM workflow_definitions WHERE name=?1",
                [name],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn totals(&self) -> Result<CatalogTotals> {
        connection::timeout(self.db, self.deadline)?;
        let (count, bytes, foreign): (i64, i64, i64) = self.db.query_row(
            "SELECT count(*), coalesce(sum(length(document)),0),
             coalesce(sum(typeof(document)<>'blob'),0) FROM workflow_definitions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        match (u64::try_from(count), u64::try_from(bytes)) {
            (Ok(count), Ok(bytes)) if foreign == 0 => Ok(CatalogTotals { count, bytes }),
            _ => Err(Error::MalformedRow),
        }
    }

    pub(crate) fn list(&self) -> Result<Vec<StoredDefinition>> {
        let totals = self.totals()?;
        if over(totals.count, totals.bytes) {
            return Err(limit_error());
        }
        connection::timeout(self.db, self.deadline)?;
        let mut statement = self
            .db
            .prepare("SELECT name, document FROM workflow_definitions")?;
        let mut rows = statement.query([])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            connection::check_deadline(self.deadline)?;
            found.push(StoredDefinition {
                name: row.get(0)?,
                document: row.get(1)?,
            });
        }
        found.sort_by_cached_key(|definition| format!("{}.json", definition.name).into_bytes());
        Ok(found)
    }
}

/// The definitions as one read transaction sees them.
pub struct DefinitionReadRows<'a>(View<'a>);

impl<'a> DefinitionReadRows<'a> {
    pub(crate) fn new(db: &'a Connection, deadline: Instant) -> Self {
        Self(View { db, deadline })
    }
    /// The document stored under exactly this name; a different case is absent.
    pub fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        self.0.get(name)
    }
    /// The stored name that equals `name` under ASCII case folding.
    pub fn find(&self, name: &str) -> Result<Option<String>> {
        self.0.find(name)
    }
    /// Every definition sorted by the bytes of `name + ".json"`, within the catalog bound.
    pub fn list(&self) -> Result<Vec<StoredDefinition>> {
        self.0.list()
    }
    pub fn totals(&self) -> Result<CatalogTotals> {
        self.0.totals()
    }
}
