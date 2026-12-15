# Ordinary Claude signed thinking placeholder

The strict ordinary production decoder admits one root assistant snapshot
whose `message.content` contains exactly one item with exactly `type`,
`thinking` and `signature`. The type is `thinking`, the thinking string is
empty and the signature is a nonempty string. The signature is opaque and
discarded; the existing 1 MiB strict line limit bounds it. The valid nonempty
session and absent or null parent are required. Recursive embedded effects
anywhere in the envelope are refused. Outer fields retain the existing strict
JSON structural limits rather than a new envelope allowlist.

The snapshot becomes one Metadata record under the existing UTF-8 session
plus attempt byte budget. Fixture and background decoder admission remain
unchanged. Ordinary assistant text and tool records retain their prior
handling, as do actual thinking and signature deltas and the tolerant reader.

Only the host line-boundary classifier produces the internal signed-thinking
marker. It reuses its parsed value and the strict decoder's shared predicate
with default strict limits. Before any background activity notification, the
writer requires an ordinary session, an already open turn and exactly one
active block. Existing initialization, session, attempt and result-phase
checks still apply. The snapshot changes no boundary and produces no
normalized event, result witness, summary, diagnostic or permission change.

The measured inputs are the selected r07 line 29 and the single-item signed
snapshots in the partial-multiblock and live-resume recordings. The r07
signature is scrubbed, so it does not establish the original signature size.
Those additional recordings establish decoder shapes only, not strict host
session qualification. Full r07 and terminal permission-denial classification
remain separate work. No storage schema or public wire contract changes.

The isolated scope passed 82 Rust tests, pinned formatting, Clippy,
architecture and legacy-name checks. The whole and split r07 subset retains
the original result and normalized event projection when line 29 is included.
Decoder coverage exercises the recorded shapes, the strict line and retained
Metadata budgets, and invalid envelopes. Host coverage exercises ordinary
turn, block and session binding, and confirms late or background refusal.
The workspace gate and exact commit are tracked in the migration handoff.
