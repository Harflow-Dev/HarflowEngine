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
moves backward. A report with retained evidence is replaced by the `evidence_unavailable` zero-observation
report (below) if its boundary precedes that evidence. A matching zombie is dead, while inaccessible or changed identities
are unknown. The recorded ancestry remains available after the original child
exits. Historic tasks without attributed evidence may omit the object. Version 1
archives written before the containment slice still decode and project, but now with
`coverage_reasons` (including `final_scan_not_recorded` once the task is terminal), so
their reports are not identical to the earlier shape.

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
`1bc1f15` (the candidate amendment of `70213d3`). The component manifest digest is
`16f8648d27c0be52bd5468bfaad50771e54bf5c4726535c046d1da3219cf2814`.
The capability remains reserved pending independent pinned-binary qualification.
A report write with a known rollback can be retried during the next scan. A
commit with uncertain durability follows the shared store’s fail-closed rule.

## Containment slice: coverage reasons, final scan and placement

This slice is report-only. Nothing signals, retains or releases a descendant, attribution
is by sampled ancestry only (each item carries `basis: sampled_ancestry`, projected and
not stored), no other process's environment is read, and the task environment is
unchanged. Live `xcodebuild` and Gradle probes are out of scope for E2; only synthetic
probes qualify the reporting.

**Reasons.** Every report carries `coverage_reasons`, a sorted duplicate-free list of
`binding_unavailable`, `collection_incomplete`, `collection_truncated`,
`evidence_unavailable`, `final_scan_not_recorded`, `refresh_incomplete`,
`root_exited_unattributable` and `sampling_interval`. `sampling_interval` is always
present on an observed report. Truncation (a collection limit was reached) and
incompleteness (a deadline expired, or the process table was unavailable or unusable) are
stored separately; a recorded item whose refresh could not be observed adds
`refresh_incomplete`. State `unknown` always has at least one reason and `none` cannot be
represented.

**Discovery gate.** Discovery runs only while the owned original child is live. Once the
owner observed the exit, or the child was reaped, including during cancel adoption or a
signal, no discovery runs, because macOS reparents descendants to launchd at the child's
exit and no ancestry from it remains. Before TERM and before KILL the owner discovers in
memory, signals the direct child exactly as before, and only then extends and publishes
the archive. Added signal latency is bounded by the 60 ms discovery deadline plus the
overrun of synchronous OS calls. Only an acknowledged skipped publication keeps TERM and
KILL on time. A fatal or unknown publication outcome keeps the existing handling (the owner
retains the uncertainty), and because the KILL is sent from a later tick, a fatal reporting
error after TERM can prevent it. The 75 ms storage deadline does not bound the
owner-to-writer exchange, which has its own send and acknowledgement deadlines.

**Final scan.** After the child exits and before the terminal publication, the owner
records one marker `{at, sequence}` exactly once. It is not an observation: it performs no
discovery and no refresh and attributes nothing. Its sequence is strictly after every
recorded observation and its time is not earlier (both clamped against a regressed clock);
the archive is validated locally before the exchange and the marker is skipped if it would
not validate. A zero-item archive is created when none exists. A marker implies
`root_exited_unattributable`, also while the task is still `running` (root exited,
terminal publication pending). A terminal report without a marker adds
`final_scan_not_recorded` and `root_exited_unattributable`; recorded items are kept and
refreshed. A stored marker is never clamped at read time: a read clock behind the marker
(or behind the evidence it follows) yields the `evidence_unavailable` zero-observation
report. The owner clamps only when it records the marker. Item admission reserves 256 of the 16,000 archive bytes so the marker fits; an
archive written before this slice that is already full has no such headroom, so its marker
can be unrecorded; in that case an unpublished archive is still flushed before the terminal.
A skipped marker publication never blocks the terminal. A fatal (non-skip) marker
publication outcome retains the owner and prevents terminal publication, for every task,
as with any other fatal reporting exchange.

**Zero-observation reports.** A task with a current-generation process binding (the
lifecycle record joined to its ownership record with a recorded child, in any phase) and
no usable evidence reports `evidence_unavailable` (plus `root_exited_unattributable` when
terminal): an evidence read failure, an archive that does not match the binding, or a
report boundary or clock that precedes the evidence. A terminal task with a binding and no
archive reports state `unknown`, no items, and `root_exited_unattributable`,
`final_scan_not_recorded` and `sampling_interval`. A damaged binding reports
`binding_unavailable` with a null root and generation; in every other report they come
from the binding. Consumers must gate on `coverage_reasons`, not on the presence of a root
or items: an `unknown` state is never an observation of absence. Any evidence failure once a
binding exists (a read error, a malformed table, a bound or clock refusal) yields
`evidence_unavailable`, never an error. A task without a binding (never
spawned, legacy rows only, another generation) and a running task with no recorded
evidence omit the report. A missing report is therefore ambiguous only for those cases.

Two omissions are deliberate. First, with no clock reading at all the report is omitted
even for a bound or damaged binding, because no valid report boundary exists to stamp it;
a regressed clock still yields `evidence_unavailable`. Second, a running task with a
binding but no archive yet omits the report, while a terminal task with a binding and no
archive still reports state `unknown` with `final_scan_not_recorded` and
`root_exited_unattributable`. An omitted report never means "none": it states nothing
about descendants, and coverage stays unknown.

**Placement.** Full status JSON carries `task.survivors`. The `cancel` reply carries
`result.survivors` as a sibling of `result.cascade`, never inside it, and the cascade
body is unchanged. The cancel report is read in a fresh snapshot after the request
commits, behind the same guard as status for the same canonical task and held root, and
its terminal flag comes from the reply's own status. A guard refusal, a failed read or a
replaced root omits `result.survivors` and never fails the committed cancel; the omission
does not mean the task never spawned. The report written by an older engine stays
readable: version 1 archives decode and project the same way.
