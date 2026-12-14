//! Bounded, independently retained production conversation rows.
use crate::{Error, Result, Store, conversation_codec as codec, ownership_read};
use hf_application::owner_runtime::DigestPort;
use hf_domain::{
    conversation::*,
    ownership::{Id, Phase},
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
pub const MAX_BINDING_BYTES: usize = 16 * 1024;
pub(crate) const SCHEMA: &str = "
CREATE TABLE conversation_bindings(
 conversation TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL UNIQUE,
 context TEXT NOT NULL UNIQUE, binding BLOB NOT NULL, source_revision INTEGER NOT NULL);
CREATE TABLE conversation_ledgers(conversation TEXT PRIMARY KEY NOT NULL,source TEXT NOT NULL UNIQUE,
 context TEXT NOT NULL UNIQUE,frame BLOB NOT NULL);
";
/// The compact binding replaces the bounded source payload with its length and
/// SHA-256 commitment. All other enrollment fields retain HFCQ1 encoding.
pub(crate) fn binding(store: &Store, e: &Enrollment) -> Result<Vec<u8>> {
    let mut compact = Ledger::new(e.clone()).map_err(Error::Conversation)?;
    compact.enrollment.source.payload.clear();
    let mut bytes = codec::encode(&store.identity.generation, &compact)?;
    bytes.extend((e.source.payload.len() as u64).to_le_bytes());
    bytes.extend(
        crate::Sha256Digest
            .digest_parts(&[&e.source.payload])
            .as_str()
            .as_bytes(),
    );
    if bytes.len() > MAX_BINDING_BYTES {
        return Err(Error::LimitExceeded);
    }
    Ok(bytes)
}
pub(crate) fn blob(tx: &Connection, id: &Id, binding: bool) -> Result<Option<Vec<u8>>> {
    let (meta_sql, data_sql, limit) = if binding {
        (
            "SELECT typeof(binding),length(binding) FROM conversation_bindings WHERE conversation=?1",
            "SELECT binding FROM conversation_bindings WHERE conversation=?1",
            MAX_BINDING_BYTES,
        )
    } else {
        (
            "SELECT typeof(frame),length(frame) FROM conversation_ledgers WHERE conversation=?1",
            "SELECT frame FROM conversation_ledgers WHERE conversation=?1",
            MAX_FRAME,
        )
    };
    let meta: Option<(String, i64)> = tx
        .query_row(meta_sql, [id.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((kind, length)) = meta else {
        return Ok(None);
    };
    if kind != "blob" || length < 0 {
        return Err(Error::Incompatible);
    }
    if usize::try_from(length).map_err(|_| Error::LimitExceeded)? > limit {
        return Err(Error::LimitExceeded);
    }
    Ok(Some(tx.query_row(data_sql, [id.as_str()], |r| r.get(0))?))
}
pub(crate) fn source(
    store: &Store,
    tx: &Connection,
    e: &Enrollment,
    high: u64,
    active: bool,
) -> Result<u64> {
    crate::ownership_write::generation(store, &e.source.generation)?;
    let snapshot =
        ownership_read::load(store, tx, &e.source.operation)?.ok_or(Error::OwnershipConflict)?;
    if snapshot.request != e.source
        || snapshot.owner.as_ref() != Some(&e.fence.owner)
        || snapshot.child.as_ref() != Some(&e.child)
        || snapshot.revision < high
        || snapshot.revision < e.fence.revision
        || !matches!(snapshot.phase, Phase::AcceptanceRecorded | Phase::Released)
        || (active
            && (snapshot.cancelled
                || snapshot.phase != Phase::AcceptanceRecorded
                || snapshot.fence().as_ref() != Some(&e.fence)))
    {
        return Err(Error::StaleOwnership);
    }
    Ok(snapshot.revision)
}
pub(crate) fn load(store: &Store, tx: &Connection, id: &Id) -> Result<(Ledger, u64)> {
    let bound = blob(tx, id, true)?;
    let frame = blob(tx, id, false)?;
    let (bound, frame) = match (bound, frame) {
        (Some(bound), Some(frame)) => (bound, frame),
        (None, None) => return Err(Error::Conversation(hf_domain::conversation::Error::Missing)),
        _ => return Err(Error::Incompatible),
    };
    let ledger = codec::decode(&store.identity.generation, &frame)?;
    if ledger.enrollment.conversation != *id || binding(store, &ledger.enrollment)? != bound {
        return Err(Error::Incompatible);
    }
    let (source_key, context_key, high): (String, String, i64) = tx.query_row(
        "SELECT CASE WHEN typeof(source)='text' AND length(CAST(source AS BLOB))=32 THEN source END,CASE WHEN typeof(context)='text' AND length(CAST(context AS BLOB))=32 THEN context END,CASE WHEN typeof(source_revision)='integer' AND source_revision>=0 THEN source_revision END FROM conversation_bindings WHERE conversation=?1",
        [id.as_str()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if source_key != ledger.enrollment.source.operation.as_str()
        || context_key != ledger.enrollment.context.as_str()
        || (high as u64) < ledger.enrollment.fence.revision
    {
        return Err(Error::Incompatible);
    }
    let frame_keys: (String, String) = tx.query_row(
        "SELECT CASE WHEN typeof(source)='text' AND length(CAST(source AS BLOB))=32 THEN source END,CASE WHEN typeof(context)='text' AND length(CAST(context AS BLOB))=32 THEN context END FROM conversation_ledgers WHERE conversation=?1",
        [id.as_str()], |r| Ok((r.get(0)?,r.get(1)?)))?;
    if frame_keys != (source_key, context_key) {
        return Err(Error::Incompatible);
    }
    let observed = source(store, tx, &ledger.enrollment, high as u64, false)?;
    Ok((ledger, observed))
}
pub(crate) fn persist(
    tx: &Transaction<'_>,
    store: &Store,
    ledger: &Ledger,
    revision: u64,
    admission: bool,
) -> Result<()> {
    let bytes = codec::encode(&store.identity.generation, ledger)?;
    if bytes
        .len()
        .checked_add(if admission { COMPLETION_RESERVE } else { 0 })
        .is_none_or(|n| n > MAX_FRAME)
    {
        return Err(Error::LimitExceeded);
    }
    tx.execute("INSERT INTO conversation_ledgers(conversation,frame,source,context) VALUES(?1,?2,?3,?4) ON CONFLICT(conversation) DO UPDATE SET frame=excluded.frame",
        params![ledger.enrollment.conversation.as_str(),bytes,ledger.enrollment.source.operation.as_str(),ledger.enrollment.context.as_str()])?;
    tx.execute(
        "UPDATE conversation_bindings SET source_revision=?2 WHERE conversation=?1",
        params![
            ledger.enrollment.conversation.as_str(),
            i64::try_from(revision).map_err(|_| Error::LimitExceeded)?
        ],
    )?;
    Ok(())
}
