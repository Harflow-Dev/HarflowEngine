//! Source revision tracking is installed only by an admitted writer transaction.
use crate::{Error, Result};
use rusqlite::{Connection, Transaction, params};

const SOURCE: &str = "CREATE TABLE statistics_index_source(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    epoch TEXT NOT NULL CHECK(typeof(epoch)='text' AND length(CAST(epoch AS BLOB))=32 AND epoch NOT GLOB '*[^0-9a-f]*'),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>0)
)";
const PAYLOAD: &str = "CREATE TABLE statistics_index_payload(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    epoch TEXT NOT NULL CHECK(typeof(epoch)='text' AND length(CAST(epoch AS BLOB))=32 AND epoch NOT GLOB '*[^0-9a-f]*'),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>0),
    version INTEGER NOT NULL CHECK(typeof(version)='integer' AND version>0),
    digest TEXT NOT NULL CHECK(typeof(digest)='text' AND length(CAST(digest AS BLOB))=64 AND digest NOT GLOB '*[^0-9a-f]*'),
    payload BLOB NOT NULL CHECK(typeof(payload)='blob' AND length(payload)>0)
)";
const FACTS: &[&str] = &[
    "id",
    "valid",
    "backend",
    "repo_path",
    "status",
    "exit_code",
    "started_at",
    "started_at_us",
    "finished_at",
    "finished_at_us",
    "title",
    "model",
    "continuation_of",
    "chain_root",
];
const COVERAGE: &[&str] = &["singleton", "version", "discovery", "ownership", "source"];

struct Artifact {
    kind: &'static str,
    name: String,
    sql: String,
}

fn trigger(table: &str, operation: &str, suffix: &str, columns: &[&str]) -> Artifact {
    let name = format!("statistics_index_{suffix}");
    let action = if columns.is_empty() {
        format!("{operation} ON {table}")
    } else {
        let changed = columns
            .iter()
            .map(|name| format!("OLD.{name} IS NOT NEW.{name}"))
            .collect::<Vec<_>>()
            .join(" OR ");
        format!(
            "{operation} OF {} ON {table} WHEN {changed}",
            columns.join(",")
        )
    };
    let sql = format!(
        "CREATE TRIGGER {name} AFTER {action} BEGIN
    UPDATE statistics_index_source SET revision=revision+1 WHERE singleton=1;
END"
    );
    Artifact {
        kind: "trigger",
        name,
        sql,
    }
}

fn artifacts() -> [Artifact; 8] {
    [
        Artifact {
            kind: "table",
            name: "statistics_index_source".into(),
            sql: SOURCE.into(),
        },
        Artifact {
            kind: "table",
            name: "statistics_index_payload".into(),
            sql: PAYLOAD.into(),
        },
        trigger("task_facts", "INSERT", "facts_insert", &[]),
        trigger("task_facts", "UPDATE", "facts_update", FACTS),
        trigger("task_facts", "DELETE", "facts_delete", &[]),
        trigger("task_dataset", "INSERT", "dataset_insert", &[]),
        trigger("task_dataset", "UPDATE", "dataset_update", COVERAGE),
        trigger("task_dataset", "DELETE", "dataset_delete", &[]),
    ]
}

/// Validate the actual installed artifacts, not just a marker row. An empty
/// component can be installed with a fresh epoch; a partial one is not repaired
/// in place because past mutations might have missed their revision trigger.
pub(super) fn enabled(db: &Connection) -> Result<bool> {
    let expected = artifacts();
    let mut seen = [false; 8];
    let mut statement = db.prepare(
        "SELECT type,CASE WHEN length(CAST(name AS BLOB))<=64 THEN name END,
                     CASE WHEN length(CAST(sql AS BLOB))<=2048 THEN sql END
         FROM main.sqlite_schema WHERE name GLOB 'statistics_index_*' LIMIT ?1",
    )?;
    let mut rows = statement.query(params![(expected.len() + 1) as i64])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: Option<String> = row.get(1)?;
        let sql: Option<String> = row.get(2)?;
        let Some(index) = expected.iter().position(|artifact| {
            kind == artifact.kind
                && name.as_deref() == Some(artifact.name.as_str())
                && sql.as_deref() == Some(artifact.sql.as_str())
        }) else {
            return Err(Error::StatisticsIndexUnavailable);
        };
        if seen[index] {
            return Err(Error::StatisticsIndexUnavailable);
        }
        seen[index] = true;
    }
    if seen.iter().all(|value| *value) {
        Ok(true)
    } else if seen.iter().all(|value| !value) {
        Ok(false)
    } else {
        Err(Error::StatisticsIndexUnavailable)
    }
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    for artifact in artifacts() {
        tx.execute_batch(&artifact.sql)?;
    }
    tx.execute(
        "INSERT INTO main.statistics_index_source VALUES(1,lower(hex(randomblob(16))),1)",
        [],
    )?;
    Ok(())
}
