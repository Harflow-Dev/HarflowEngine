# Ordinary Claude thinking-token telemetry

The strict ordinary production decoder admits root `system:thinking_tokens`
as one inert Metadata record. The exact envelope permits `type`, `subtype`,
`session_id`, `estimated_tokens`, `estimated_tokens_delta`, optional `uuid`
and optional `parent_tool_use_id`. The session must be a valid nonempty
identifier; the parent must be absent or null. A present UUID must be a
36-character dashed hexadecimal string. Unknown fields, recursive effects,
null UUIDs and malformed fields are refused.

Both counters must be unsigned JSON integers at most 1,000,000,000. The pinned
r07 recording contains two such records with both counters equal to zero
and a UUID. Admission of nonzero counters within the bound, an absent UUID
and an explicit null parent are bounded policy choices, not measured shapes.
The ordinary task-summary root-envelope validation and existing Metadata
UTF-8 session-plus-attempt byte accounting are shared with this path.

The existing writer enforces initialization, session and attempt binding and
completed-result boundaries. Telemetry may occur before the result, including
within an open turn or block. It is excluded from the post-result inert
allowlist. A later telemetry record therefore records a gap while preserving
the original result witness through the existing writer path.

The record supplies no normalized event, quota diagnostic, result witness,
task summary, permission change or boundary mutation. Background inventory
and fixture-mode behavior are unchanged. Assistant thinking content and
permission-denial records remain separate parity work. No schema, public
wire contract, host composition or backend launch change is introduced.

The isolated scope passed 95 Rust tests, pinned formatting and Clippy. The
host replays the selected r07 turn with both telemetry records and without
them. It verifies each exact raw stream, offset changes, equal result digest,
summary and normalized event kinds. Decoder coverage exercises ordinary,
fixture and background boundaries, counter ranges, and the event-byte budget.
The workspace gate and exact commit are tracked in the migration handoff.
