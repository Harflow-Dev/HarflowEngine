//! Bounds are checked before decoding any stored reservation payload.
use crate::{Error, Result, connection};
use hf_domain::{
    ownership::Id,
    resource_ledger::{Binding, Fence, MAX_ACTIVE, Reservation, ResourceNames, Snapshot, State},
};
use rusqlite::{Connection, params};
use std::{collections::BTreeMap, time::Instant};

const SHAPE: &str = "typeof(reservation)='text' AND length(CAST(reservation AS BLOB))=32
 AND typeof(owner)='text' AND length(CAST(owner AS BLOB))=32
 AND typeof(root)='text' AND length(CAST(root AS BLOB))=32
 AND typeof(attempt)='text' AND length(CAST(attempt AS BLOB))=32
 AND typeof(sequence)='blob' AND length(sequence)=8
 AND typeof(revision)='blob' AND length(revision)=8
 AND typeof(state)='integer' AND state IN(0,1)
 AND typeof(names)='text' AND length(CAST(names AS BLOB)) BETWEEN 1 AND 1039";

fn id(value: String) -> Result<Id> {
    let parsed = Id::new(value.clone()).map_err(|_| Error::MalformedResourceLedger)?;
    if parsed.as_str() != value {
        return Err(Error::MalformedResourceLedger);
    }
    Ok(parsed)
}

fn number(bytes: Vec<u8>) -> Result<u64> {
    let array: [u8; 8] = bytes
        .try_into()
        .map_err(|_| Error::MalformedResourceLedger)?;
    Ok(u64::from_be_bytes(array))
}

fn preflight(db: &Connection, deadline: Instant) -> Result<()> {
    connection::timeout(db, deadline)?;
    let count: i64 = db.query_row(
        "SELECT count(*) FROM (SELECT 1 FROM resource_reservations LIMIT 4097)",
        [],
        |row| row.get(0),
    )?;
    let count = usize::try_from(count).map_err(|_| Error::MalformedResourceLedger)?;
    if count > MAX_ACTIVE {
        return Err(Error::MalformedResourceLedger);
    }
    connection::timeout(db, deadline)?;
    let invalid: bool = db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM resource_reservations WHERE NOT coalesce(({SHAPE}),0))"
        ),
        [],
        |row| row.get(0),
    )?;
    if invalid {
        return Err(Error::MalformedResourceLedger);
    }
    Ok(())
}

pub(crate) fn load(db: &Connection, root: &Id, deadline: Instant) -> Result<Snapshot> {
    preflight(db, deadline)?;
    connection::timeout(db, deadline)?;
    let (count, valid): (i64, i64) = db.query_row(
        "SELECT count(*),coalesce(sum(singleton=1 AND typeof(next_sequence)='blob'
         AND length(next_sequence)=8),0) FROM (SELECT * FROM resource_sequence LIMIT 2)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if count != 1 || valid != 1 {
        return Err(Error::MalformedResourceLedger);
    }
    let next = number(db.query_row(
        "SELECT next_sequence FROM resource_sequence WHERE singleton=1",
        [],
        |row| row.get(0),
    )?)?;
    let mut query = db.prepare(
        "SELECT reservation,owner,root,attempt,sequence,revision,state,names
        FROM resource_reservations ORDER BY sequence LIMIT 4097",
    )?;
    let mut source = query.query([])?;
    let mut rows = Vec::new();
    while let Some(row) = source.next()? {
        connection::check_deadline(deadline)?;
        let names: String = row.get(7)?;
        let names = ResourceNames::new(names.split('\n').map(str::to_owned).collect())
            .map_err(|_| Error::MalformedResourceLedger)?;
        rows.push(Reservation {
            fence: Fence {
                binding: Binding {
                    reservation: id(row.get(0)?)?,
                    owner: id(row.get(1)?)?,
                    root: id(row.get(2)?)?,
                    attempt: id(row.get(3)?)?,
                },
                sequence: number(row.get(4)?)?,
                revision: number(row.get(5)?)?,
            },
            names,
            state: if row.get::<_, i64>(6)? == 0 {
                State::Queued
            } else {
                State::Held
            },
        });
    }
    Snapshot::new(root.clone(), rows, next).map_err(|_| Error::MalformedResourceLedger)
}

pub(crate) fn save(
    db: &Connection,
    before: &Snapshot,
    after: &Snapshot,
    deadline: Instant,
) -> Result<()> {
    let old: BTreeMap<_, _> = before
        .rows()
        .iter()
        .map(|row| (row.fence.sequence, row))
        .collect();
    let new: BTreeMap<_, _> = after
        .rows()
        .iter()
        .map(|row| (row.fence.sequence, row))
        .collect();
    for (sequence, row) in &old {
        if !new.contains_key(sequence) {
            connection::timeout(db, deadline)?;
            db.execute(
                "DELETE FROM resource_reservations WHERE reservation=?1",
                [row.fence.binding.reservation.as_str()],
            )?;
        }
    }
    for (sequence, row) in new {
        connection::timeout(db, deadline)?;
        if old.get(&sequence).is_some_and(|prior| **prior == *row) {
            continue;
        }
        let binding = &row.fence.binding;
        db.execute(
            "INSERT INTO resource_reservations VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
            ON CONFLICT(reservation) DO UPDATE SET revision=excluded.revision,state=excluded.state",
            params![
                binding.reservation.as_str(),
                binding.owner.as_str(),
                binding.root.as_str(),
                binding.attempt.as_str(),
                row.fence.sequence.to_be_bytes().as_slice(),
                row.fence.revision.to_be_bytes().as_slice(),
                i64::from(row.state == State::Held),
                row.names.as_slice().join("\n")
            ],
        )?;
    }
    if before.next_sequence() != after.next_sequence() {
        connection::timeout(db, deadline)?;
        db.execute(
            "UPDATE resource_sequence SET next_sequence=?1 WHERE singleton=1",
            [after.next_sequence().to_be_bytes().as_slice()],
        )?;
    }
    Ok(())
}
