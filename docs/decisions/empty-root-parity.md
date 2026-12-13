# Empty-root parity with the Python engine

## Decision

Owner decision, 2026-11-23: fix the Rust engine so that `run` on an existing empty root behaves
like the Python engine instead of failing with an opaque `invalid_params`. Only `run`, and any
operation that writes, initializes an empty root.

- U10 is retained: reads and control operations never initialize a root. They give the Python
  engine's outcome class and create nothing.
- One predicate (`root_is_empty`) decides "empty" for `state-inspect`, the reads, `run` and
  recovery evidence. A root is empty when it holds nothing but this engine's regular `store.lock`
  and `io.lock`.
- `run` on a stray (unmarked, non-empty) root answers `state_incompatible` with `data.reason`
  `unmarked_nonempty`, as the reads do, instead of `invalid_params`.
- Store-open and inventory failures in `run` keep `invalid_params` with specific, path-safe text.
- `state-recover` on an unmarked non-empty root with no store reserved names passes owner evidence
  with the basis `no_store` and archives the root aside, as Python does.

## Deliberate contract deviation (owner-accepted, Q3, 2026-11-23)

`HarflowMCP/docs/contracts.md:76-80` describes the Python engine's file names and legacy adoption.
The Rust engine deviates on purpose: it does not adopt the legacy four-directory layout as empty,
and it treats the Python engine's lock and pending names (`.harflow-store.lock`,
`.harflow-store.json.pending`) as non-empty (`unmarked_nonempty`). Reason: safety. The two engines
must never write into each other's in-flight roots. Python treats these as empty; Rust does not.
Public codes, exit codes and `data` fields are unchanged; no error code is added.

## Pre-T0 guarantee (Rust engine only)

For `run` on the Rust engine, `state_incompatible` with a state-ownership `data.reason`, and
`state_busy`, are definite refusals made before T0: no inventory write, launch reservation, launch
intent, record, probe or spawn. The Python engine gives no such guarantee (its `ctl.py` wraps a
`StateOwnershipError` from inside `_execute`, possibly after reservation). Clients must not rely on
it for Python-engine runs. A `state_incompatible` with no `data.reason` is not a definite refusal.

## Cross-engine race

A Rust `run` and a Python run starting on the same empty root at once: each engine refuses what it
sees as foreign, and the root may end up `unmarked_nonempty` to both. At worst both refuse; if the
Rust unlink of lock files it created in a refused recovery ran, Python may complete and own the
root. State recovery clears such a root.

## Known gap

A Rust `run` that crashes mid-initialization leaves the database, WAL and watermark without
`store.identity`. `run` then refuses `unmarked_nonempty`, and recovery keeps the `unreadable`
basis (reserved names are present), answering `ambiguous_owner`. Rust tooling cannot recover that
root; Python's equivalent reads as empty.

Further known gaps:

- (a) Closed. A marked store without its `task_dataset` row (a crash between the initialization
  releasing its leases and `open_runtime` committing the row) gets the row from `run`, through the
  same idempotent write the initializer uses. A racing initializer and run leave one row.
- (b) Half closed. A crashed initializer, seen after a `Busy`, now gives a prompt `unmarked_nonempty`:
  the run probes `store.lock` again on every pass. Still open: a live shared holder on a broken
  marked store. Reads answer `state_incompatible` promptly; `run` waits to the cutoff and answers
  `state_busy`, then resolves when the holder exits. This is by design.
- (c) `state-inspect` offers recovery (`recovery_supported: true`) for roots holding only the
  Python lock or only the pending marker, which `state-recover` always refuses
  (`ambiguous_owner`) because those names are reserved by design (R4).

## Bounds

- Recovery `no_store` applies only to a non-empty root with a complete listing and no reserved name
  of either engine; the legacy layout, Python lock and pending names, and Rust store files keep
  `unreadable`. `Basis::NoStore` is Rust-private (journal field value `no_store`), not contract surface.
- Busy handling: every lease acquisition on the run path is retried until the command deadline
  less a 5-second launch reserve, then `state_busy`. After T0 the ctl waits up to 35 s for the
  owner's reply (the owner's 30-second startup budget plus 5 s), instead of the rest of the 15-second
  deadline. A marked store without its `task_dataset` row
  gets the row from `run`; reads report an empty store. A busy `io.lock` is retried the same way, until
  the cutoff; `Busy` from the T0 preparation is `state_busy`.
