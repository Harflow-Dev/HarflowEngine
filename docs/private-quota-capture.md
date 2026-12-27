# Private quota capture

Fresh schema 14 retains `private_quota_captures`, a task point key holding the first
quota diagnostic from an eligible LF-terminated stdout or stderr line. Schema 13
and older roots refuse through the existing marker/database gate
without migration, conversion or repair. The positional execution observation
codec, public identity, output contract and wire remain unchanged.

The existing detector supplies only a typed category, reason, supported source
and optional validated reset scalar. The row also records exact lifecycle binding,
schema, extent offsets, SHA-256 extent digest, both retained file identities and
the existing capture-source binding. It stores no captured bytes, prompts,
credentials or arbitrary provider records. There is no historical scan, ranked
index, public command or capability in this slice.

The platform adapter reads a bounded extent through its original descriptor and
revalidates the root, file identities, LF terminator, source digest and extent
digest under the append deadline. Its immutable proof has private fields and
implements the application witness port. Storage constructs the admission request
from its loaded fenced lifecycle evidence, actual child and previous/next raw
endpoints. The selected channel must advance past its previous endpoint; the
line may begin in an earlier capture. Bounds are 1 MiB + LF for stdout and 64 KiB
+ LF for stderr. The proof requires normal capture admission even with no events
and requires an `ObservationCommitted` delta. A plain insert rejects duplicates.

Storage accepts `stream:turn.failed` under the same stdout extent and channel
rules as `stream:error`. Claude settlement continues to refuse that source.
Codex launch and settlement wiring belongs to a later slice. That wiring must
omit quota evidence for a longer line and still settle the run as failed.

Captures before launch acceptance remain eligible. When an acceptance row exists,
its exact typed source digest must agree. The byte-identical source-binding helper
is shared by acceptance, capture verification and storage; no path grants authority.
Scanner and terminal diagnostic advancement follow successful raw acknowledgement.
Background output, unterminated fragments, omitted lines and later scanner results
supply no private proof. Existing cancellation, observation-gap, raw-offset and
terminal disclosure rules remain independent of this fact.

The transaction commits raw progress, normalized events and the private row
atomically. Verification failure poisons raw capture before SQLite; admission or
insert failure rolls back the complete transaction. An uncertain commit leaves
the writer poisoned without retry or acknowledgement. A validated row read after
reopening establishes committed capture evidence, including for an active or
interrupted writer. Absence supplies no evidence and grants no retry or repair.
`Store::read_private_quota_capture` is an internal bounded point witness, not a
public index or historical coverage claim. Offline fixtures do not qualify live
providers, permissions or production release.
