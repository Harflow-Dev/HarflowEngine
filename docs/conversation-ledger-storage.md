# Typed conversation ledger storage

Fresh roots use schema 12, retaining the conversation layout introduced in schema 11. Older and newer layouts refuse through the existing
marker/database version gate before writes; no upgrade, fixture promotion or
mixed writer protocol is provided. Historical schema descriptions retain their
own stage versions.

`Store::conversation_ledger()` supplies the typed `ConversationStorePort` adapter.
The existing `Store` implementation and reserved `__r06/` fixture keys remain
separate. No ctl operation, capability, host composition, delivery or production
evidence admission is added. `Scope::Production` remains refused.

Each point lookup reads one `conversation_bindings` row and one
`conversation_ledgers` row within the same transaction. The binding permanently
holds the conversation, unique source operation, unique context, compact exact
enrollment commitment and source revision high-water. The frame holds the
root-bound HFCQ1 ledger and mirrors unique source/context keys, independently
retaining their reservation if the binding row is lost. Both halves and their
keys must agree; single-half loss, damage and oversized values refuse without
repair, rebinding or fallback. Neither table has cascading deletion.

The binding uses an enrollment-only HFCQ1 record with an empty source payload,
followed by the original payload's eight-byte length and 64-byte SHA-256 digest.
The full payload remains in the ledger and the typed ownership request. Every
ordinary load checks the compact commitment and exact current ownership request;
a digest alone never admits enrollment. All identifiers and root identity are
bounded at 32 bytes, digests at 64 bytes and process boot identities at 36 bytes.
With the payload replaced, the fixed collection of enrollment fields, empty
ledger metadata and payload commitment is below 2 KiB even at their maxima,
within the 16 KiB binding ceiling. The full valid 16,384-byte enrollment payload
therefore fits without reducing its accepted bound.

Both BLOBs undergo SQLite type and actual stored-length probes before allocation
under the same transaction. Binding and frame ceilings are respectively 16 KiB
and 4 MiB. Enrollment and new sends additionally reserve 1 MiB within the frame
budget for completion. Completion, cancellation and retained replay may use the
full frame budget. Dedicated row bounds do not enlarge `Store::Limits` or change
other tables' default 1 MiB limit.

Mutations use the existing single Store transaction and durable watermark.
The source revision high-water starts at the exact enrollment fence. A successful
ledger mutation advances it to the exact verified source observation in that
transaction. Read-only observations reject regression without advancing it.
Current active-fence checks remain mandatory for new send and claim; exact
retained replay and correlated completion survive cancellation or release when
all binding and high-water checks hold. A grant is created only after a new claim
commits durably, and replay never recreates it. Unknown commit outcomes retain
the existing refusal and readback semantics.
