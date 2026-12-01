# Task survivor reporting

On macOS arm64, full JSON `harflow-ctl status TASK --json` can include a
`task.survivors` object for tasks whose original owner recorded a scan. A
`present` result identifies at least one attributed process that matched at the
time of the status sample. `unknown` can mean the observer could not identify
an escaped descendant, or could no longer verify a previously recorded process.
Even an empty scan leaves coverage unknown.

The owner samples while the original child is running. Discovery uses a bounded
process table, then two passes recheck every identity and parent relationship
between the candidate and the original child. The evidence is non-atomic and
can miss processes that exit, reparent or escape between samples. The name is a
bounded executable basename. Status refreshes the recorded identities after
caller authorization, outside the database snapshot. Samples have their own
epoch-microsecond timestamps within the report boundary. The sequence uses the
same clock, so separate reads can have regressing sequences if the wall clock
moves backward. A report is omitted if its boundary precedes retained evidence. A matching zombie is dead, while inaccessible or changed identities
are unknown. The recorded ancestry remains available after the original child
exits. Historic tasks without attributed evidence may omit the object.

The original writer commits an optional versioned evidence archive under its
existing fence. The table binds the task, operation, attempt and store generation.
A reader compares the archive's attempt and root identity against that durable
binding. Existing roots without the table remain readable. Evidence writes use
the existing commit watermark and leave lifecycle and list revisions alone.
The archive admits at most 32 items, 33 ancestry sample pairs and 16,000
encoded bytes. All work is bounded by collection and refresh deadlines subject
to synchronous OS calls. Observed inventory truncation remains visible on later
reads. Cancellation, slot decisions and replay continue to follow their own
independent evidence.

The reporting spec and synthetic fixtures are vendored from HarflowMCP
`70213d3ab1b7fe02397f06845d823f195b68d089`. The component manifest digest is
`2f28d435caa34bdf1f3b159e870d1e68d383b7e3b5e45b66eab467e3a901d4dc`.
The capability remains reserved pending independent pinned-binary qualification.
A report write with a known rollback can be retried during the next scan. A
commit with uncertain durability follows the shared store’s fail-closed rule.
