# Private resource ledger storage

Fresh roots use schema 13, retaining `resource_sequence` and `resource_reservations` introduced in schema 12. Older layouts
refuse without conversion. This is an internal capacity-one adapter; no public
CLI, host execution, configured capacity, phase or borrowing behavior is added.

The ledger holds at most 4,096 active reservations. Each reservation names between
one and 16 sorted unique validated resource names. Its immutable binding contains
the caller-known reservation ID, owner, attempt and canonical Store identity
generation. The binding's `root` is that store generation, not a task or workflow
root. Empty ledgers still enforce the store generation.

The singleton next insertion sequence and each row's sequence and revision use
eight-byte big-endian unsigned encodings. Names use bounded newline-separated
ASCII text, with at most 1,039 bytes. The adapter bounds the active count and checks
stored types and byte lengths before reading row payloads, then validates the
complete ordered snapshot. Missing, malformed, overlapping held, mixed-generation
or over-limit evidence refuses without repair or eviction.

All mutations use the Store's existing immediate transaction and single commit
path. The complete snapshot is read and qualified within that transaction, the
pure transition is planned, and only changed point state is written. Sequence
and revision arithmetic is checked before changes persist. An unchanged plan
rolls back without advancing the commit sequence or publishing a task-list change.

The grant pass retains FIFO fairness among overlapping queued names while disjoint
requests may pass. A final withdrawal runs one grant pass before conditionally
removing a still-queued row. A row promoted to held is retained with its updated
revision; removing a blocked waiter does not trigger a second pass. Qualified
release requires an exact owner, attempt, store generation, insertion sequence
and revision. Unknown or surviving evidence retains names. Trusted internal
callers must supply qualified owning-attempt terminal evidence or queued
never-started evidence; a terminal status or survivor projection is insufficient.
This adapter performs no evidence observation or reconciliation itself.

`CommitOutcomeUnknown` is returned without a reservation result, retry or execution.
An exact binding lookup can recover the recorded row under the same owner, attempt
and store generation. Absence supplies no authority to enqueue again or execute.
Released and withdrawn rows are removed, while the durable insertion sequence is
retained so reusing an ID cannot authorize a stale write against a later row.

This storage slice does not establish live resource-release qualification,
authenticated approval, human repair or full resource parity.
