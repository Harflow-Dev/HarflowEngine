use crate::{Error, Result};
use rusqlite::Connection;
const ARTIFACTS: [(&str, &str); 2] = [
    (
        "statistics_ordered_manifest",
        "CREATE TABLE statistics_ordered_manifest(singleton INTEGER PRIMARY KEY CHECK(singleton=1), version INTEGER NOT NULL CHECK(version=2), epoch TEXT NOT NULL, revision INTEGER NOT NULL, count INTEGER NOT NULL CHECK(count BETWEEN 0 AND 10000), bytes INTEGER NOT NULL CHECK(bytes BETWEEN 0 AND 8388608), digest TEXT NOT NULL, metadata BLOB NOT NULL, metadata_digest TEXT NOT NULL)",
    ),
    (
        "statistics_ordered_rows",
        "CREATE TABLE statistics_ordered_rows(started_at REAL NOT NULL, task TEXT NOT NULL UNIQUE, payload BLOB NOT NULL, digest TEXT NOT NULL, PRIMARY KEY(started_at,task)) WITHOUT ROWID",
    ),
];
pub(super) fn enabled(db: &Connection) -> Result<bool> {
    let mut statement = db.prepare("SELECT type,CASE WHEN length(CAST(name AS BLOB))<=64 THEN name END,CASE WHEN length(CAST(sql AS BLOB))<=2048 THEN sql END FROM main.sqlite_schema WHERE (name GLOB 'statistics_ordered_*' OR tbl_name GLOB 'statistics_ordered_*') AND NOT(type='index' AND sql IS NULL) LIMIT 3")?;
    let mut rows = statement.query([])?;
    let mut seen = [false; 2];
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: Option<String> = row.get(1)?;
        let sql: Option<String> = row.get(2)?;
        let Some(index) = ARTIFACTS.iter().position(|(n, s)| {
            kind == "table" && name.as_deref() == Some(*n) && sql.as_deref() == Some(*s)
        }) else {
            return Err(Error::StatisticsIndexUnavailable);
        };
        seen[index] = true;
    }
    if seen == [true; 2] {
        Ok(true)
    } else if seen == [false; 2] {
        Ok(false)
    } else {
        Err(Error::StatisticsIndexUnavailable)
    }
}
pub(super) fn install(db: &Connection) -> Result<()> {
    for (_, sql) in ARTIFACTS {
        db.execute_batch(sql)?;
    }
    Ok(())
}
