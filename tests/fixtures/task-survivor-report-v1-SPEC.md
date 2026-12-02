# Task survivor report v1 — reporting only

Candidate `task-survivor-report-v1`, reserved capability `task-survivor-report.v1`.
The owner approved this reporting-only scope on 2026-12-01. This is a canonical
specification and synthetic conformance oracle, specified but unimplemented. The
capability is not advertised; Python runtime support is false. Public `contracts/v1`,
version-info and runtime behavior are unchanged. Rust adoption follows a separately
reviewed contract pin. Assets: `contracts/candidates/task-survivor-report-v1/`.

The older combined `task-survivors-v1` candidate remains separate and unchanged.
Its D12 recommendation remains unapproved as a whole. Reporting approval confers
no signalling, slot retention/release, settlement, replay or resume authority.

## Envelope and bounds

Use the existing C1 candidate envelope, version 1, kind `report`, with
`document.survivors` containing the report and its supplied evidence. Evidence is
part of this specification shape, not a claim that the checker collected it.
The checker checks internal consistency of supplied observations; it cannot
authenticate their source, prove their truth or perform OS identity qualification.
It never inspects or signals processes.

The report has `root` (the original recorded task-child OS identity), `generation`
(the durable attempt generation, 32 lowercase hexadecimal characters), `at` and
`sequence` (positive integer observation boundary), `method: sampled_ancestry`,
`atomic: false`, `inventory: partial|unknown`, `state: present|unknown`, boolean
`truncated`, `nodes`, and `items`. Times are integer microseconds on one observation
clock; sequence numbers are monotonically increasing observation-batch numbers
within the generation. Equal sequence numbers denote one collection cycle; timestamps retain actual sample times. Ordering must
hold in both dimensions. Different generations' clocks/sequences are not compared.
The producer binds the root and generation to the original durable attempt; neither
a PID nor an OS read supplies an engine generation. Root replacement requires a
new attempt binding, never rebinding old descendants to a current process.

At most 32 retained descendant identities/items and 33 ancestry nodes are allowed
(the latter includes the original root). Each item's chain has 2–8 nodes. Names
are presentation strings of 1–64 UTF-8 bytes, never authority. Duplicate item OS
identities are invalid. Process identities use the existing PID (2–2147483647),
start seconds, start microseconds, and boot UUID grammar. The shared decoder's
24,576-byte specimen, depth-16 and array-64 limits also apply independently.
These maxima are ceilings, not a promise that all maximum-sized combinations fit;
collectors must truncate earlier to obey aggregate byte and storage budgets.
`truncated: true` requires `inventory: partial`. Collector deadlines, table-byte
limits and storage publication budgets require qualification in the later runtime
implementation; no synthetic fixture certifies those operational bounds.

## Positive sampled attribution

Each shared ancestry node contains `before` and `after` observations. Each
observation is `{identity, ppid, zombie, at, sequence}`: a full OS identity, parent
PID (1–2147483647), boolean zombie status, and observation stamp. Item fields are
`{name, identity, generation, chain, refresh, state}`. `chain` indexes the node
array in descendant-to-root order. It starts with the item's full identity and
ends with the original recorded child's full identity.

Every node must share the root boot UUID, have the same full identity before and after and be non-zombie
in both passes. Every child-to-parent edge must match the next node's PID in
both passes. Every first-pass read must precede every second-pass read in that
chain. All second-pass observations precede its refresh, which precedes the
report boundary. Repeated indexes/PIDs and over-budget chains refuse attribution.
Intermediate identity reuse or parent-edge changes refuse attribution even when
the root and leaf endpoints remain stable. The original root's own parent is
outside the chain and may change.

This is qualified sampled ancestry, **not proof of causal spawning provenance or
uninterrupted ancestry**. Reads are non-atomic; changes can occur between them,
including a parent edge changing and returning. PID/PPID process-table rows are
discovery input only; shared process groups or sessions cannot establish attribution.
Missing/inaccessible/cyclic/unstable/over-budget chains cannot create attributed
items. They leave coverage unknown or partial. A producer omits unqualified
candidates rather than inventing attribution. This oracle rejects an item whose
supplied positive attribution evidence is inconsistent.

## Refresh and freshness

`refresh` is `{at, sequence, freshness, result, observation}`. `freshness` is
`current` exactly when its sequence equals the report sequence and its timestamp
is no later than the report boundary; a lower sequence is `historical`. Current
means sampled during that collection cycle, not guaranteed alive at status-read time. `result` is `observed`, `missing` or `inaccessible`. An observed
result supplies a full observation with the identical refresh stamp; other results
must supply null. Historical observations remain evidence about their recorded
time and always project an item state of `unknown` at this report boundary.

A current observed matching identity yields `alive` only when non-zombie; a matching
zombie yields `dead`. PID reuse/start or boot mismatch yields `unknown`. Missing
or inaccessible refresh yields `unknown`; absence is not a death certificate.
A failed refresh cannot retain historical alive as current. The checker recomputes
item states, rejecting contradictory claimed states, then derives report `present`
when any item is alive and `unknown` otherwise. Even all-dead or empty samples
remain unknown. Sampling never yields complete coverage or `none_observed`.

Previously positively attributed descendants can be refreshed after reparenting,
process-group/session escape or original-root exit. Their attribution chain is
historical, still bound to its durable generation; refresh compares the descendant's
full identity and does not require its current parent to match the old chain.
An unseen escape before discovery remains unknown. A generation change requires
separate historical reporting, never current attribution under the new generation.
Producer persistence and reader freshness policy must preserve the recorded report
stamp; reading an old report does not make it current at read time.

## Amendment: coverage reasons, final scan, basis and placement (additive, optional)

This amendment is made in place to the unadvertised candidate. It is additive and optional: it changes
no existing field, refusal code or `contracts/v1` fixture, adds no Python engine behaviour (Python
runtime support stays false and the Python engine is frozen at 0.0.14) and releases nothing. Older
replies simply lack the new fields; consumers treat absent as unknown.

**Shape-conditional rules.** A report is *new-shape* exactly when it has a `coverage_reasons` key.
A report without that key is *old-shape* and validates exactly as before (every earlier specimen is
unchanged). All rules below apply only to new-shape reports.

**Placement.** The report appears at `task.survivors` in a status document, and at
`result.survivors` in a cancel reply as a sibling of `cascade`, never inside it. Cascade semantics
are unchanged, and a `survivors` key inside `cascade` is invalid (a consumer may treat a truthy
`cascade.survivors` as an unsettled cascade). Candidate specimens carry the status document's
`status` as `document.status`, and cancel specimens use
`document.cancel_result = {cascade, survivors, status}`. Status-dependent rules apply only when a
status is present. Terminal statuses are `completed`, `failed`, `timed_out` and `cancelled`; any other
status (for example `running`) is non-terminal.

**`coverage_reasons`.** A duplicate-free array in ascending code-point order (Python `sorted` / byte
order) drawn from `sampling_interval`, `root_exited_unattributable`, `collection_truncated`, `collection_incomplete`,
`final_scan_not_recorded`, `refresh_incomplete`, `evidence_unavailable` and `binding_unavailable`.
`sampling_interval` is a documented always-on reason, required whenever `method` is
`sampled_ancestry`, except on the two zero-observation reports below. `truncated` is true exactly
when `collection_truncated` is present. A report whose `state` is `unknown` always has at least one
reason. `none` stays unrepresentable.

**`final_scan`.** Required on new-shape reports: `null` or `{at, sequence}` (no outcome field). It is
an exit marker, not an observation: it records that the owner saw the root exit and attributes no
process. When non-null it requires `root_exited_unattributable`, regardless of status, and excludes
`final_scan_not_recorded`. Its `sequence` is strictly greater than every node observation sequence
and its `at` is not earlier than any node observation `at`; neither may be later than the report
boundary. A running report with a non-null `final_scan` is valid and means "root exited, terminal
publication pending". A running report never carries `final_scan_not_recorded`. A terminal report
requires `root_exited_unattributable`, and without a `final_scan` it also requires
`final_scan_not_recorded`, except for the zero-observation reports below (`evidence_unavailable`
makes `final_scan_not_recorded` optional; `binding_unavailable` is exempt from these rules).

**Per-item `basis`.** Required on every item of a new-shape report, with the single value
`sampled_ancestry`. Environment, process-group and session bases are rejected.

**Zero-observation reports.** `evidence_unavailable`: the task has a valid binding but the stored
evidence cannot be used. State and `inventory` are `unknown`, there are no items or nodes,
`final_scan` is null, root and generation come from the binding, and `sampling_interval` is not
required. A terminal status requires `root_exited_unattributable`; `final_scan_not_recorded` is
optional. `binding_unavailable`: the task's process binding is damaged, so no identity may be
invented. `root` and `generation` are null (a non-null `generation` is a `fields` error),
`coverage_reasons` is exactly `[binding_unavailable]`, `inventory` and `state` are `unknown`, there
are no items or nodes, and `final_scan` is null. This is distinguishable from an omitted report (for
example, a task that never spawned). `root` null is valid only with `binding_unavailable`, and
status-dependent rules do not apply to it.

**Producer notes.** A producer that cannot read evidence for a bound task (an evidence read error,
an archive that fails matching, or a clock or report-boundary refusal) emits `evidence_unavailable`
and never presents historical observations as current. A failed post-commit cancel snapshot omits
`result.survivors` even for a bound task, so a missing report never means "never spawned" on its own.
A fatal reporting error after TERM can prevent KILL; that lifecycle behaviour is unchanged and is
now newly reachable.

**Out of scope (E2).** Live `xcodebuild` and Gradle probes are out of scope for E2 containment
qualification: only synthetic probes qualify the reporting.

## Specimens and adoption

Hand-authored cases exercise UTF-8 bounds, item bounds, unknown coverage, escaped
recorded descendants, failed/historical refresh, PID reuse, zombies, generation
mismatch and intermediate instability. The oracle rejects inconsistent summaries
and evidence; manifest hashes pin exact bytes and this specification. Run
`python3 scripts/generate-c1-candidate-fixtures.py --check --only task-survivor-report-v1`.
No runtime collection, signalling, retention policy or deployed capability follows
from passing these synthetic fixtures.
