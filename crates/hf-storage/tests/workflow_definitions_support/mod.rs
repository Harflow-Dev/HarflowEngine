#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Helpers for the workflow definition tests: small write and read wrappers over a store.

use crate::fixture_support::later;
use hf_storage::{Change, Put, ReadSession, Store, StoredDefinition};

/// Puts every `(name, document)` pair in one committed transaction and returns the results.
pub fn put_all(store: &Store, rows: &[(&str, &[u8])]) -> Vec<Put> {
    store
        .workflow_definitions_write(later(30), |rows_api| {
            let mut results = Vec::new();
            for (name, document) in rows {
                results.push(rows_api.put(name, document)?);
            }
            Ok::<_, hf_storage::Error>(Change::Changed(results))
        })
        .unwrap()
        .unwrap()
}

/// One put in its own committed transaction.
pub fn put_one(store: &Store, name: &str, document: &[u8]) -> Put {
    put_all(store, &[(name, document)]).remove(0)
}

/// Every stored definition as a fresh read session sees it.
pub fn listed(session: &ReadSession) -> Vec<StoredDefinition> {
    session
        .workflow_definitions(later(30), |rows| rows.list())
        .unwrap()
}

pub fn names(session: &ReadSession) -> Vec<String> {
    listed(session).into_iter().map(|d| d.name).collect()
}

pub fn document(session: &ReadSession, name: &str) -> Option<Vec<u8>> {
    session
        .workflow_definitions(later(30), |rows| rows.get(name))
        .unwrap()
}

/// As `put_one`, for setup whose result does not matter.
pub fn seed(store: &Store, name: &str, document: &[u8]) {
    let _ = put_one(store, name, document);
}
