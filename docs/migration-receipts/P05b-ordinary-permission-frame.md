# Ordinary permission-denied framing

Strict ordinary decoding admits only the measured root
`system:permission_denied` envelope with `decision_reason_type=workingDir`.
All nine measured keys are required, including the dashed UUID. Only the
optional null parent is allowed beyond those keys. Session, tool-use ID and
tool name use existing bounded identifier validation. Reason and message are
strings under the existing strict line limit; recursive effect refusal scans
the full envelope. The record uses existing Metadata accounting.

The parsed-line host marker carries only the bounded tool-use ID. The
initialized ordinary host requires its exact session and attempt, no terminal
result, a closed turn without open blocks, and an outstanding root tool with
that ID. The frame leaves that tool outstanding until its existing accepted
tool result. The displayed name is inert because the host ledger retains only
parent and ID. Background and fixture decoding remain excluded, as do the
production/tolerant stream-boundary functions and post-result inert allowlist.

The frame creates no action, diagnostic, denial report, normalized event,
result, boundary, permission decision or continuation authority. The accepted
root result remains the only denial-display authority. Full r07 replay and
offset comparisons are described in [fixture comparison](../fixture-byte-comparison.md).
Invalid or uncorrelated replacement frames retain refusal controls. No D15,
runtime qualification, continuation policy, schema or public contract changes
are introduced. Other decision types retain strict refusal.

The isolated scope passed 100 Rust tests, pinned formatting, Clippy,
architecture and legacy checks, and three Python fixture guard tests. The
whole and split r07 replays include and remove only the measured frame and
verify the 432-byte raw offset difference, result digest, summary, denial
display and unchanged normalized event sequence. The exact workspace gate
and commit are tracked in the migration handoff.
