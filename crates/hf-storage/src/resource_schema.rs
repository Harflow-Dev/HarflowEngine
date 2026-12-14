//! Fresh-root schema only; prior layouts are never converted.
pub(crate) const SCHEMA: &str = "
CREATE TABLE resource_sequence(
 singleton INTEGER PRIMARY KEY CHECK(singleton=1),
 next_sequence BLOB NOT NULL CHECK(typeof(next_sequence)='blob' AND length(next_sequence)=8));
INSERT INTO resource_sequence VALUES(1,x'0000000000000001');
CREATE TABLE resource_reservations(
 reservation TEXT PRIMARY KEY NOT NULL CHECK(typeof(reservation)='text' AND length(CAST(reservation AS BLOB))=32),
 owner TEXT NOT NULL CHECK(typeof(owner)='text' AND length(CAST(owner AS BLOB))=32),
 root TEXT NOT NULL CHECK(typeof(root)='text' AND length(CAST(root AS BLOB))=32),
 attempt TEXT NOT NULL CHECK(typeof(attempt)='text' AND length(CAST(attempt AS BLOB))=32),
 sequence BLOB NOT NULL UNIQUE CHECK(typeof(sequence)='blob' AND length(sequence)=8),
 revision BLOB NOT NULL CHECK(typeof(revision)='blob' AND length(revision)=8),
 state INTEGER NOT NULL CHECK(typeof(state)='integer' AND state IN(0,1)),
 names TEXT NOT NULL CHECK(typeof(names)='text' AND length(CAST(names AS BLOB)) BETWEEN 1 AND 1039)
) WITHOUT ROWID;";
