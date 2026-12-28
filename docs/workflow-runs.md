# Workflow runs

The private run document codec qualifies the persisted JSON envelope and its
ordered run payload before storage and again on read-back. It preserves additive
JSON fields. Each document is bounded to 4 MiB and 80 levels of JSON containers,
including its envelope. The codec has no storage or runtime effects.

Deferred sections are refused during qualification with their location in the run.

| Section | Slice |
|---|---|
| `caller_record` | Managed start |
| Run and invocation `inherited_context` | P19 |
| `interaction_handover` | P18b |
| Result snapshot enforcement, outcome, Git baseline and nonempty writable path grants | P18b |
| Steering schema 2, ledger extensions and ledger rows | P22 |
| Poststart state, markers, settlement and normal progress receipts | P22 |

## State rules

`settling` and the qualified completion time are derived on read and never
stored. The first document of a run is built in one write. An update maintains
the sequence, the update and resume times, the completion time with its sequence
witness, the attention checkpoint and the root failure and pause markers. It
clears suspension fields that were only carried over into an active status.

An update does not maintain these fields yet:

| Field | Slice |
|---|---|
| `interaction_epoch`, steering owner, control and checkpoint revisions | P22 |
| Conversation delivery, retention and checkpoints; steering turn receipts; poststart state | P22 |
| `messages` | P18d |
| Notification points, terminal points, eviction count and error | P18c |
| `interaction_history` for accepted answers | The slice that accepts answers |

## Preview

Preview plans native child permissions for a pinned definition tree from
injected eligibility and approval answers, checks invocation resources and
worktree use, and returns the definition, contract and preview hashes. The
repository path arrives resolved. No production adapter answers the questions yet.

## Status, detail and history output

A decoded run first receives its derived values (completion time, settling,
steering summary). The status document takes every live addition (on-demand
view, approvals, pending inputs, checkpoint, interactions, messages) as an
explicit input and refuses a missing one that applies to the run. The compact
form, the 2 KiB header and the history page are bounded and mark every cut.
Detail returns lossless JSON chunks whose cursor binds the run, view, content
hash and offset. Field selection keeps the questions of a run that needs input
and the diagnostics of a placeholder. The Monitor views and restricted views of
managed callers are not built.

## List page

Runs are listed newest first by creation time and run id over a port that the
storage slice will implement. A page holds at most 100 headers and 128 KiB. A
filtered page examines at most 2,000 rows, reports whether the scan stopped
early and gives no active total; rows are visited one at a time. Cursors bind
the store, the active flag and the filters. A placeholder header anywhere, or
among named or related runs, makes history and counts incomplete. Related
headers are limited to 32 ids and 64 KiB; fields are selected last.
