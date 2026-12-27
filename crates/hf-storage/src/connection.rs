use crate::{APPLICATION_ID, Error, Identity, Result, SCHEMA_VERSION};
use rusqlite::Connection;
use std::{
    fs::File,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};
pub(crate) fn check_deadline(deadline: Instant) -> Result<()> {
    if Instant::now() >= deadline {
        Err(Error::DeadlineExceeded)
    } else {
        Ok(())
    }
}
pub(crate) fn timeout(connection: &Connection, deadline: Instant) -> Result<()> {
    check_deadline(deadline)?;
    connection.busy_timeout(
        deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(30)),
    )?;
    Ok(())
}
pub(crate) fn qualify_header(path: &Path) -> Result<()> {
    read_header(path, false)
}
/// As `qualify_header`, but a foreign application id is `ForeignStore`.
pub(crate) fn qualify_header_distinct(path: &Path) -> Result<()> {
    read_header(path, true)
}
fn read_header(path: &Path, distinct: bool) -> Result<()> {
    let mut header = [0; 100];
    File::open(path)?
        .read_exact(&mut header)
        .map_err(|_| Error::Incompatible)?;
    if distinct {
        check_page(&header, true)
    } else {
        qualify_page(&header)
    }
}
pub(crate) fn qualify_page(header: &[u8]) -> Result<()> {
    check_page(header, false)
}
fn check_page(header: &[u8], distinct: bool) -> Result<()> {
    if &header[..16] != b"SQLite format 3\0" {
        return Err(Error::Incompatible);
    }
    let version = u32::from_be_bytes([header[60], header[61], header[62], header[63]]);
    let application = u32::from_be_bytes([header[68], header[69], header[70], header[71]]);
    if application != APPLICATION_ID {
        return Err(if distinct {
            Error::ForeignStore
        } else {
            Error::Incompatible
        });
    }
    if version > SCHEMA_VERSION {
        return Err(Error::FutureSchema);
    }
    if version != SCHEMA_VERSION {
        return Err(Error::Incompatible);
    }
    Ok(())
}
pub(crate) fn identity(connection: &Connection, deadline: Instant) -> Result<Identity> {
    timeout(connection, deadline)?;
    let application: u32 =
        connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    timeout(connection, deadline)?;
    let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if application != APPLICATION_ID {
        return Err(Error::Incompatible);
    }
    if version > SCHEMA_VERSION {
        return Err(Error::FutureSchema);
    }
    if version != SCHEMA_VERSION {
        return Err(Error::Incompatible);
    }
    timeout(connection, deadline)?;
    let generation: Option<String> = connection.query_row(
        "SELECT CASE WHEN typeof(generation)='text' AND length(CAST(generation AS BLOB))=32 THEN generation ELSE NULL END FROM store_identity WHERE singleton=1",
        [],
        |row| row.get(0),
    )?;
    let generation = generation.ok_or(Error::Incompatible)?;
    if generation.len() != 32
        || !generation
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(Error::Incompatible);
    }
    Ok(Identity {
        generation,
        schema_version: version,
    })
}
pub(crate) fn suppress_checkpoints(connection: &Connection) -> Result<()> {
    use rusqlite::config::DbConfig;
    let option = DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE;
    connection.set_db_config(option, true)?;
    if !connection.db_config(option)? {
        return Err(Error::Incompatible);
    }
    connection.pragma_update(None, "wal_autocheckpoint", 0)?;
    let value: u32 = connection.pragma_query_value(None, "wal_autocheckpoint", |row| row.get(0))?;
    if value != 0 {
        return Err(Error::Incompatible);
    }
    Ok(())
}
pub(crate) fn configure(connection: &Connection, deadline: Instant) -> Result<()> {
    timeout(connection, deadline)?;
    let mode: String = connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    timeout(connection, deadline)?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    timeout(connection, deadline)?;
    connection.pragma_update(None, "foreign_keys", true)?;
    timeout(connection, deadline)?;
    let sync: u32 = connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
    timeout(connection, deadline)?;
    let foreign: u32 = connection.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
    if mode != "wal" || sync != 2 || foreign != 1 {
        return Err(Error::Incompatible);
    }
    check_deadline(deadline)
}
pub(crate) enum InitialCheckpoint {
    Truncate,
    KeepFrames,
}
pub(crate) fn initialize(
    connection: &mut Connection,
    deadline: Instant,
    checkpoint: InitialCheckpoint,
) -> Result<()> {
    let transaction = connection.transaction()?;
    transaction.execute_batch(&format!("PRAGMA application_id={APPLICATION_ID}; PRAGMA user_version={SCHEMA_VERSION};
        CREATE TABLE store_identity(singleton INTEGER PRIMARY KEY CHECK(singleton=1),generation TEXT NOT NULL);
        INSERT INTO store_identity VALUES(1,lower(hex(randomblob(16))));
        CREATE TABLE fixture_records(key TEXT PRIMARY KEY NOT NULL,value BLOB NOT NULL);"))?;
    transaction.execute_batch(crate::ownership_schema::SCHEMA)?;
    transaction.execute_batch(crate::conversation_rows::SCHEMA)?;
    transaction.execute_batch(crate::capture_schema::SCHEMA)?;
    transaction.execute_batch(crate::task_fixture::TASK_SCHEMA)?;
    transaction.execute_batch(crate::watch_meta::SCHEMA)?;
    transaction.execute_batch(crate::event_fixture::EVENT_SCHEMA)?;
    transaction.execute_batch(crate::fixture_schema::FACTS_SCHEMA)?;
    transaction.execute_batch(crate::launch_attempts::SCHEMA)?;
    transaction.execute_batch(crate::chain_stops::SCHEMA)?;
    transaction.execute_batch(crate::write_tx::SEQUENCE_SCHEMA)?;
    transaction.execute_batch(crate::lifecycle_codec::SCHEMA)?;
    transaction.execute_batch(crate::cancel_request::SCHEMA)?;
    transaction.execute_batch(crate::workflow_definitions::SCHEMA)?;
    transaction.execute_batch(crate::resource_schema::SCHEMA)?;
    transaction.execute_batch(&crate::quota_capture::schema())?;
    timeout(&transaction, deadline)?;
    transaction
        .commit()
        .map_err(|_| Error::CommitOutcomeUnknown)?;
    // Publish the fixed schema in the main file before allowing header qualification.
    timeout(connection, deadline)?;
    let statement = match checkpoint {
        InitialCheckpoint::Truncate => "PRAGMA wal_checkpoint(TRUNCATE)",
        InitialCheckpoint::KeepFrames => "PRAGMA wal_checkpoint(FULL)",
    };
    let (busy, log, done): (u32, i64, i64) = connection.query_row(statement, [], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    if busy != 0 || log != done {
        return Err(Error::Busy);
    }
    Ok(())
}

pub(crate) fn open_source(
    binding: &crate::binding::Binding,
    identity: &Identity,
    deadline: Instant,
    policy: crate::CheckpointPolicy,
) -> Result<Connection> {
    binding.check()?;
    #[cfg(all(test, unix))]
    crate::tests::stage("before_source_open");
    self::check_deadline(deadline)?;
    let connection = Connection::open_with_flags(
        binding.database(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    self::suppress_checkpoints(&connection)?;
    #[cfg(all(test, unix))]
    crate::tests::stage("after_source_open");
    if self::identity(&connection, deadline)? != *identity {
        return Err(Error::Replaced);
    }
    crate::write_tx::require_sequence(&connection)?;
    self::configure(&connection, deadline)?;
    if policy == crate::CheckpointPolicy::Owner {
        limit_journal(&connection, deadline)?;
    }
    binding.check()?;
    Ok(connection)
}

/// Owner policy: cut `-wal` to `JOURNAL_SIZE_LIMIT` at the next write after a complete checkpoint.
fn limit_journal(connection: &Connection, deadline: Instant) -> Result<()> {
    timeout(connection, deadline)?;
    let limit = i64::try_from(crate::JOURNAL_SIZE_LIMIT).map_err(|_| Error::Incompatible)?;
    connection.pragma_update(None, "journal_size_limit", limit)?;
    let value: i64 = connection.pragma_query_value(None, "journal_size_limit", |row| row.get(0))?;
    if value != limit {
        return Err(Error::Incompatible);
    }
    Ok(())
}

/// A short-lived read-write connection for one bounded PASSIVE, opened without maintenance
/// of any kind: the source connection's protections (read-write, no create, identity and
/// sequence validation, both checkpoint suppressions, `synchronous=FULL`, binding check),
/// and no journal limit because it never commits. The caller drops it after use.
pub(crate) fn open_transient(
    binding: &crate::binding::Binding,
    identity: &Identity,
    deadline: Instant,
) -> Result<Connection> {
    open_source(
        binding,
        identity,
        deadline,
        crate::CheckpointPolicy::Suppressed,
    )
}
