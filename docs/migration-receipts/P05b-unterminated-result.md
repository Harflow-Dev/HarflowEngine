# P05b: successful ordinary result at stdout EOF

## Scope

The ordinary writer can publish a strictly decoded successful root result from
an exact nonempty stdout suffix without LF. The decoder peeks without changing
its pending bytes. Session, attempt, init, tool and turn boundaries, exact raw
endpoints, clean capture, owner settlement, exit zero and absence of adopted
cancellation gate eligibility. Final stderr diagnostics take precedence before
storage entry. Unadopted pending cancellation requests retain ordinary settlement
semantics.

A dedicated internal EOF-result publication reuses the fenced terminal
transaction with the actual stored prior observation. It validates ordinary
observation and outcome rules, canonical usage proof, next usage sequence,
adjacent task_finished sequence, unchanged raw offsets, result witness and
truncation state. The ordinary normalized-event budget remains 64 MiB minus
131,072 bytes before terminal reserve; the transaction accounts for both events
once and advances the lifecycle revision once. The usage event, task_finished,
result observation and task/watch projection commit together. Store failures
propagate without a second mutation or fallback. The parser closes only after
confirmed publication; no stdout byte is synthesized or appended.

The generic capture path still refuses unchanged offsets. Background correction
admissions are separate. No schema, public wire contract, capability, provider
route or live runtime qualification changes.

## Validation

The isolated scope passed 59 Rust tests, pinned formatting, Clippy, architecture,
and legacy-name checks. It replayed the pinned synthetic result and the r01
recording with its final LF removed. Coverage includes exact raw bytes and witness,
adjacent events, one revision increment, event bounds and truncation, cancellation,
strict fallback, no acknowledgement or fallback after a storage refusal, and
process fault cuts immediately before and after commit.
The tests use recorded output and isolated temporary state. The exclusive
workspace gate is tracked in the migration handoff.
