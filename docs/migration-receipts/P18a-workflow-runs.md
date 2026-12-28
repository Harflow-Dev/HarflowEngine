# P18a workflow runs

## Stage 1 scope

The internal run document codec reads and writes bounded schema 1 envelopes.
Domain qualification follows the pinned HarflowMCP `3ce4b9d9` descriptor order.
The interfaces layer renders refusals. The host proves each candidate reads back
before returning its bytes.

Deferred authority and the owning slices are listed in
[Workflow runs](../workflow-runs.md). No command, table or capability is opened.

## Verification

- Comparison with HarflowMCP `3ce4b9d9`: 42,991 recorded cases over 5,957 field
  locations match in verdict and refusal text. The corpus regenerates byte for
  byte with hash seeds 0 and 1.
- Formatting, clippy for all targets of the three touched crates, the hf-domain
  and hf-interfaces tests, the stored-definition replays, and the architecture
  and legacy-name checks pass. The full workspace gate has not run for this stage.

Deliberate differences: documents over 4 MiB or 80 levels are refused when
written; deferred sections are refused by name; lone surrogates are refused and
malformed values that crash the reference are ordinary refusals; unreadable bytes
use the wording of stored definitions and a byte order mark is not accepted.

## Stage 2: state rules and the initial document

962 recorded cases of the real reference `create_run` and `update_run` match,
including key order: the initial document, 392 status pairs, suspension fields,
root markers, attention checkpoints, settling and the completion witness.
The sequence is refused beyond a signed 64-bit integer. The initial document is
one write where the reference makes two.

## Stage 3: preview

48 previews of the real reference `preview_workflow_run` match as whole
documents, including key order, refusal text and the order and number of
eligibility and approval questions; three candidate-key cases match as well.
Existing snapshot replays pass unchanged after the scope check was split off.

## Stage 4: status, detail and history output

514 recorded cases of the reference output functions match in ordered text and
refusals, with ASCII, two-byte and astral text at the cut lengths and around
every size budget. Differences: unknown field names are refused without a
suggestion, and a detail cursor re-encoded as UTF-16, UTF-32 or with a byte
order mark is refused.

## Stage 5: list page

101 recorded cases of real reference catalogs match in ordered text, row order
and refusals while following the cursors to the end. Differences: no
index-preparation states, so a page over a placeholder reports the ready source
state with incomplete history and counts, and named or related reads keep the
healthy headers; a list cursor with a byte order mark is refused; title folding
uses upper then lower case; no suggestions for unknown names.
