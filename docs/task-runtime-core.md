# Task runtime transaction core

This unqualified implementation stage adds storage/application/interfaces seams for
one unrestricted Claude task. It does not expose public run/cancel, qualify a
production inherited invitation, or establish release compatibility.

`prepare_launch_intent` is the actual private T0 transaction. Its SHA-256-checked
metadata is at most 16 KiB and raw UTF-8 prompt at most 4 MiB. It creates ownership,
lifecycle, immutable intent and reserved launch-attempt rows only. It rotates
paging evidence, never the task watch revision. `prepare_lifecycle` remains a
closed legacy foundation and must not be used by public launch composition.

`publish_launch_spawn` is T2. Under exact owner/root/attempt fence and lifecycle
CAS, it requires the observed original child and a running TaskCreate that
materializes the immutable prompt and metadata. Public task/header/prompt/process
rows, ownership SpawnObserved, launch state and task watch become visible in one
commit. The direct ChildRecorded legacy delta refuses production private intents.

For an ordinary Claude launch with exact live stdin, T2 also appends the initial
`user_message` at sequence 1. This covers legacy launches and declared `Required`
launches, including the default public run policy and live launch options. It
excludes positional and pipe-once stdin, declared `Incidental`, isolated idle
fixtures and pre-spawn refusals. Live incidental input remains a P-P05B-6 deviation
pending joint review of its input and background-event ordering.

The trusted projection uses the digest-checked stored prompt and existing Spawn
timestamp, `source=initial`, null `source_ts` and null `raw_offset`, with the v1
envelope and scalar-safe preview bounds. It records accepted launch input intent
before stdin delivery; it does not acknowledge delivery or backend acceptance.
The fresh event stream, task rows, normalized bytes including LF, projection
truncation and lifecycle/ownership/watch revisions commit together. Each revision
advances once. A late failure rolls back the complete publication; uncertain
writer outcomes retain the existing fail-closed handling without retry.

Only positively committed Spawn evidence advances the ordinary decoder sequence
to 2. The next actual stdout init still produces `task_started`; later backend,
EOF usage and terminal events share the same contiguous sequence. With no stdout,
the terminal event uses sequence 2. Raw capture offsets and startup acceptance
remain independent and unchanged, including when initial input is interrupted
after Spawn commits.

`record_launch_acceptance` separately persists the endpoint/source binding and
AcceptanceRecorded after trusted read-only admission of the child, listener and
raw sources. A path string alone grants no authority. Endpoint syntax is bounded
to the macOS Unix path budget and rejects control characters and dot components.

`publish_task_terminal` admits only original-child observed exit, actual drain and
input closure with a trusted retained-owner join/FIFO proof and trusted raw
capture admission. Sticky cancellation wins; completed requires zero exit and a
successful matched result witness; timed_out is allowed only with a recorded non-success result witness. It atomically publishes final facts, served
header/status, task_finished and EOF log facts, lifecycle evidence and watch
revision. It does not release ownership, infer descendant containment or prove
backend/workflow settlement. Ordinary lifecycle event publication still rejects
arbitrary task_finished.

The interfaces production projection includes canonical unrestricted Claude
 enforcement disclosure, the existing event envelope and the baseline status field
inventory. Unobserved metrics, current responder/owner identity
and raw/event path observations are explicit null/unknown rather than inferred
values. Structured auxiliary surfaces preserve canonical refusal shapes: queued
followups and artifacts are unavailable; approval summary carries the canonical
uncertainty/error with zero placeholder counters; recovery activity reports its
unmet confirmed-capture-loss prerequisite. Those counters do not establish empty
observed inventories. Unavailable followups have a null queued_followup_count.
The native NeedsYou reader deliberately treats the uncertain approval summary as
unreadable; supplying a structured object does not fabricate a clear approval
ledger. Actual ledger observation and runtime owner/capture population still
require qualification before public routing. Task header/status blobs
have a dedicated 16 KiB production cap; row and cumulative read budgets remain
unchanged and SQL sizes are checked before allocation. Historical fixture replacement
keeps its 2048-byte cap. A 2049-byte blob seeded outside that wrapper is now within
the production read bound; such former oversized fixtures need explicit test-owner
reclassification. T0 preflights worst-case spawn and terminal projection sizes.
The terminal preflight includes the adopted v1 intent with its fixed sequence and
longest valid timestamp encoding before a child can exist. Summary text remains
optional and falls back to the no-summary projection when it exceeds the cap.
No missing observation is inferred from a result, timer, stored endpoint or
successful storage call.

`initialize_runtime` initializes only a fresh Rust-owned root using the same
neutral initialization implementation as fixture wrappers, with injected
WriterOptions durability, then records authoritative empty catalog coverage.
Existing roots are not upgraded. `RootHold::revalidate` checks the retained
physical identity without acquiring another lease. `retained_runtime_processes`
provides bounded deny-only owner/child evidence even before public TaskCreate;
complete authenticated caller/peer OS qualification remains a platform gate.

Counted production blob chunks use HFTC-v1, at most 16 KiB payload and 24 KiB
frame. Duplicate/out-of-order/changed total/digest/length transfers refuse. A
completed transfer remains untrusted until storage recomputes SHA-256. HFTI-v1 is
only a closed immutable intent digest helper and is refused by canonical admission.
HFTI-v2 binds exact root physical source/generation, logical ownership and CLI
sessions, task/operation/attempt/reservation, caller/dispatcher identities, ctl/backend
pins, cwd, environment/prompt/metadata/configuration/invocation digests, measured
version and fixed policy/budget versions. Inherited channel, live parent/peer and
physical source checks remain mandatory platform/host admission; decoded bytes
alone grant nothing. HFOP fixture permissions and assignment remain unchanged.

The run environment travels as HFTE-v1 and is bound by one shared definition in
hf-domain: at most 4096 entries, 4096 bytes per key, 131072 bytes per `KEY=value\0`
record and 786432 bytes in total, counted as the kernel counts (record bytes plus 8
bytes per entry for the pointer). The encoding is at most 13 bytes of prefix plus that
total, so the owner's receive limit is derived from the bounds and stays under the 4 MiB
blob ceiling. The owner receive also has an overall 15 s deadline from the first
frame. Dispatch admission refuses an environment over the count or size bounds with a
dedicated refusal, before any state is created or changed.

HFTCANCEL-v1 remains a closed legacy codec with no production caller. Durable
requests supersede its socket peer-generation transport assumption. The bounded
canonical cancel formatter preserves result.task_id/status/cascade, always reports
incomplete descendant coverage, and never advertises the cascade capability.

Schema 9 adds an independent `cancel_requests` row bound to task, operation,
attempt and root generation. `request_cancel` inserts only for a public,
nonterminal `SpawnObserved` task. It commits the fixed `user_requested` reason
and a UTC RFC 3339 timestamp through the complete Store durability path without
advancing the lifecycle revision, ownership fence or task watch. Replays preserve
the first request and roll back without publication. Adopted intents and terminal
facts are returned from the same transaction; an unadopted request on a terminal
task reports already terminal.

`pending_cancel_request` is read-only. `adopt_cancel_request` reads the request
and applies `CancelCommitted` in one exact-fence/lifecycle-CAS transaction,
copying its timestamp to `accepted_at`, advancing both revisions and publishing
the task watch. An empty or already-adopted poll rolls back. Terminal projection
ignores unadopted requests. Schema 8 and older roots refuse without migration.

The original owner sends private `PollCancel` commands (HFTQ-v1 opcode 6) after
capture exchanges and a live-child observation, at 100 ms intervals of loop time.
The writer checks for an unadopted request read-only before entering its permanent
write poison guard. Empty polls acknowledge `NoRequest` without a revision change;
successful adoption acknowledges `Adopted` with both revisions advanced once.
HFTA-v2 carries a trailing outcome byte: 0 `Plain`, 1 `NoRequest`, 2 `Adopted`.
Unknown codes and illegal operation/outcome pairs refuse. The owner validates all
acknowledged identities, source binding, stream ends and predicted revisions before
updating its cached envelope. Any uncertainty stops further polls and signals.

Only an acknowledged adoption permits direct-child SIGTERM, after rechecking exit.
One SIGKILL may follow after five seconds if the child remains unreaped. No process
group is signalled; refused signal observations remain private evidence. A natural
exit observed before adoption prevents any later poll, and unadopted requests
remain durable without changing that terminal result. An adoption followed by a
natural exit still projects `cancelled` with the actual exit code. The canonical
header/status include the adopted intent's sequence, `recorded` state and accepted
timestamp only for `cancelled`. A successful committed result witness permits its
bounded display summary even with a nonzero or signal exit after cancellation.
Both terminal validators recompose these exact bytes from the same evidence.
The public macOS arm64 `cancel TASK [--json]` path admits the caller before task
lookup, resolves a full id or unique prefix through a read-only snapshot, then
reobserves the caller before the request commit. The complete run mutation
inventory is shared by both paths. The storage transaction derives the exact
task/operation/attempt/root binding and rechecks terminal, replay and phase
outcomes before insertion. Missing or empty roots and pending-only launches answer
unknown task without creating state. A recorded running task without a lifecycle
row also refuses as unknown because it has no admitted writer binding; the stored
status alone does not grant cancellation authority. Prefix replies preserve `resolved_from`.
Only an uncertain request commit returns exit 3; other refusals return exit 1.
The separate `task-cancel-intent.v1` capability does not advertise cascade control.

`resume TASK [TEXT] [--json]` performs the same caller admission and read-only task
resolution, then checks optional text and the recorded agent process directly.
Python whitespace stripping includes U+001C through U+001F. A missing/invalid pid
is not alive; a positively absent or replaced recorded process is dead; uncertain
process observations refuse as still running even for stored terminal tasks.
This adapter does not use status projection's forced terminal verdict. A dead
task still refuses with `Resume is unavailable in this checkpoint.` There is no
spawn, write-capable Store open, request record or missing-root creation on resume.
Root selection is lexical and follows the run/cancel dispatch path; root state
classification and task resolution follow caller observation. Public control
source support does not establish runtime qualification or production adoption.

Caller authority is cooperative admission, as for run. Both take the complete
bounded deny inventory before a mutation and reobserve the original caller
immediately before the commit; the inventory is not part of the request write
transaction. Direct filesystem writers are outside that admission boundary.
Write-side cancellation open/request attempts retry only the storage layer's exact
pre-effect `Busy` error, with a five-millisecond backoff under the original
15-second deadline. Every attempt retains the resolved task id and original root
hold, revalidates the private physical root and reobserves the original caller.
Authority/inventory failures, other storage errors and uncertain commit outcomes
are returned immediately and never retried. A write-side open error never asserts
that a cancellation request was committed.
Resume opens existing root/lease files and holds a shared process lease, but
creates no lock files and writes no task or lifecycle record.

Task reads now derive nonterminal capture supervision from the task's recorded
original owner. The read-only snapshot left-joins the lifecycle binding to the
ownership row, requiring canonical operation/attempt/root-generation identities,
the current store generation and an unreleased spawned/accepted phase. Invalid,
foreign, missing or malformed owner evidence leaves the task visible with an
undecidable owner. The selected owner text is capped at 160 bytes and counted
against the existing row budget before allocation; only that optional evidence
column tolerates invalid UTF-8 or an undecodable identity.

One command caches each PID observation and compares it independently to the
recorded agent and owner identities. Owner `alive`, `dead` and `undecidable`
derive capture `live`, `lost_with_owner` and `unknown`. Dead owners also derive
`closed_with_owner` input; other owner verdicts preserve both stored input fields.
The shared task view supplies status, list and page documents, including bounded
brief/listing projections. Supervision process labels use `undecidable`, while
the preexisting top-level process-identity classifier retains its `uncertain`
spelling. Terminal tasks keep their stored terminal supervision and trimming.

Event reads apply the same cached owner observation before deriving the log
object and its change token. Page-size retries reuse that log/token; cursor
validation remains bound to task/filter/stream generation and position rather
than log state. Owner observations never update stored headers, lifecycle facts,
watch revisions, capture offsets, EOF or terminal outcomes. Response change tokens
may change when owner observation changes between commands.

The command deadline brackets process-provider observations and the enclosing
snapshot checks expiry on exit. The direct kernel calls have no hard syscall
timeout; an overrun becomes unknown and an expired command is refused. This is a
soft deadline, not a bounded kernel-call or shutdown guarantee.

The original writer now closes on owner-channel EOF only at a healthy command
boundary: an empty frame prefix, no pending acknowledgement bytes, an unpoisoned
writer/store/channel, fully published raw capture, coherent raw/prepared state and
an unchanged held root. Returning from the previous command establishes durable
completion and a fully sent acknowledgement; it cannot establish that the owner
received it. No further mutation is admitted after this EOF observation.

This path consumes the runtime explicitly. An independent original-root hold
remains until Store, raw/prepared capture and channel descriptors have closed.
Store closure suppresses SQLite checkpoint-on-close and performs no final WAL
maintenance. The last independent hold then drops; the writer emits the
best-effort `owner_lost` diagnostic through the still-open stderr descriptor and
returns zero. It writes no lifecycle/release/terminal record and signals no process.
The agent is the owner's child, so writer shutdown does not establish its death.

Partial-frame EOF retains with `partial_frame`; a buffered command whose parent
validation fails retains with `owner_lost_buffered`; failed acknowledgement sends
retain with `ack_send`; poisoned or unhealthy boundary state retains with
`poisoned`. An actual unknown commit retains with `uncertain_commit`; a precommit
watermark failure is poisoned rather than evidence of a new commit. Existing
startup/service/finish causes otherwise remain unchanged. The no-surviving-writer
claim is limited to the healthy EOF boundary; retention races still require
survivor reporting and separately authorized cleanup. D5 read-time owner-loss
supervision remains independent of writer shutdown.

After the last SQLite handle closes, a later read-only open may rebuild the cold
shared-memory WAL index (`store.sqlite3-shm`). This SQLite coordination metadata
change is distinct from task, lifecycle, database, WAL and raw-capture state; it
opens no writer and publishes no logical state. Exact sidecar fingerprint checks
therefore distinguish warm read sessions from the first cold read after shutdown.
Even warm readers may update shared-memory reader marks and its mtime; durable
database/WAL/raw bytes and persisted revisions remain unchanged.

The strict participant decoder validates every retained preparation. A Prepared row
contributes only its dispatcher identity; the qualified ordinary caller parent is
never agent evidence. After T1, only the retained actual owner/child identities
contribute: that owner must be recorded before every effectful probe, so probe
ancestry remains visible without denying unrelated commands from the same shell.
The exact-current-Prepared exclusion removes only a fully equal persisted request
row; matching identities in other operations remain evidence. Unreadable, legacy, malformed or over-budget preparations
refuse the complete inventory rather than implying no agent. A positively admitted
pre-agent refusal writes only not_started/reason and private lifecycle revision;
claim and T2 then permanently refuse replay. An unsettled probe or unknown commit
cannot supply that admission.

Writer bootstrap uses distinct HFTW-v1 bounded to 16380 payload bytes (leaving
four bytes for the 16 KiB length frame). It binds a canonical absolute root locator,
complete HFTI-v2 invitation, original OwnerClaim and independently observed writer
identity. HFTR-v1 WriterReady binds those identities and lifecycle/ownership
revision 1, and may be emitted only after positively committed OwnerClaimed.
Parsing either message grants no root, process or custody authority; platform/host
must independently compare actual inherited parent/self, binary pins and root
physical source. Truncated, trailing, malformed or over-budget messages refuse.

The host library now composes validation-only owner/writer entry, the private
transaction adapter and the bounded original writer-child handoff. Mutation or
transport uncertainty permanently poisons protocol work while retaining the
original root, process and descriptors. A separate discard tick attempts stdout
and stderr independently without storage or further protocol writes. Cached
WriterReady is historical T1 evidence, not current liveness or cleanup proof.
Inherited stdio is cloned; dropping a channel does not close original descriptors
0/1/2 or prove EOF. No private/public ctl route, complete owner execution loop or
OS-backed admission qualification is established by these source adapters.

Malformed backend output never poisons the writer. The stream validates a line completely
before its result, summary or terminal facts reach the observation. The first malformed line
(undecodable bytes, a boundary or record violation, an oversized line, or a partial last line
at exit) stops decoding, records an observation gap and closes the agent's input; later bytes
are still appended raw and committed. A result line accepted earlier, in the same batch or an
earlier one, stands and storage decides the status; without one the task ends `failed` with
its real exit code. The summary is never published after malformed output. Local failures
(timestamps, counters) still poison. An initialized ordinary capture may close on a nonempty,
bounded, valid UTF-8 Python-blank stdout fragment only after valid settlement, fully published
raw capture, exact proof/raw/committed endpoints on both pipes, matching decoder and retained
pending bytes, and no prior loss, gap or adopted cancellation. This clears both pending buffers
without changing raw bytes, offsets, result witnesses or normalized events. Other tails and
background captures retain strict EOF handling; invalid settlement publishes no terminal.

The capture reader holds one pending batch (at most 16384 bytes per stream) in front of its
four-batch queue. A full queue keeps the batch pending and the reader keeps reading the streams
that still have room; a stream at its cap leaves the poll set, so its pipe fills and the child
blocks: that is the backpressure, and a fast child loses nothing, whether it writes unbuffered
lines or a 1 MiB burst. The reader loses bytes only on a stall, when the queue stays full with a
pending batch and nothing is dequeued for the stall bound (2 s, a policy bound that is above the
measured healthy commit gaps and below the 5 s steady-state exchange and input deadlines (the startup
ones share 30 s), not proof that the writer is unhealthy), or on a disconnect. The discard is then sticky and the pending and later
bytes count as discarded. A requested discard or a stop also counts the pending bytes as
discarded but never carries a loss cause and never qualifies. The loop ends only when both
streams are finished and nothing is pending, so a descendant that holds a pipe keeps the
reader alive until a real end of file. Per stream, while the reader buffers, read = delivered +
discarded + pending; a settlement requires nothing pending.

A stall or disconnect is a loss, not a discard request. The owner closes the agent's input
once, keeps exchanging the queued batches, and settles with `qualify_with_loss`: every
ordinary settlement constraint holds except that bytes are accounted per stream as read =
delivered + discarded, with the committed ends equal to the delivered bytes, and a requested
discard never qualifies. The `Finish` opcode carries the cause:

| Opcode | Meaning | `loss.raw` |
| --- | --- | --- |
| 2 | no capture loss | empty |
| 4 | stall loss | `capture-known-loss stall\n` (25 bytes) |
| 5 | disconnect loss | `capture-known-loss disconnect\n` (30 bytes) |

Every other opcode is refused. A `loss.raw` is classified by its exact contents: empty is no
loss, the two lines above are stall and disconnect, the line `capture-known-loss\n` written
before causes existed is an unspecified loss (opcode 4 used to mean a generic loss, so a legacy
record never reads as a stall), and any other content, or an absent file where a loss is
flagged, is an unknown cause. The writer re-reads the file after recording and refuses a
second, inconsistent cause (it poisons); the same cause is idempotent. The stored loss flag
stays boolean and the public projection is unchanged. The writer durably records the known
loss before the terminal; if that fails it is poisoned and no terminal follows. The loss is
private evidence (`capture_known_loss`, `loss.raw`, the gap); a task with a successful result
and exit 0 remains publicly `completed`. A prompt larger than the agent's stdin pipe, sent
while the agent floods stdout before it reads, ends as a stall loss once the agent resumes
reading within the input deadline; an agent that never reads its input poisons the owner,
which retains.

State root mode: a root created by a run is mode 0700 (before the umask), so it never has
group or other permission bits. The dispatcher refuses an existing root that is not a
directory owned by the current user with no group or other permissions, as `invalid_params`
with exit 1, before the store is opened and before anything changes, and checks the same
predicate again, against the identity stamped in the invitation, immediately before the launch
intent. The raw payload writer applies the same predicate (`open_private_root`).

An owner that retains after its writer started writes a private `owner-retained.cause` file
once, synchronously and best effort, before its retention loop. It is created exclusively with
mode 0600 under the attempt's private payload directory (no symlinked component; missing
directories are created 0700 and their parent flushed), holds at most 4096 bytes and ends with
an `end` line, and is flushed with its parent. Its fields are the owner phase (`start`, `tick`
or `settle_writer`), the error kind, the OS error number or `-`, and the writer's source tag
(`raw_capture_prepare`, `claim`, `ready_flush`, `service`, `finish`, or `-`); it never holds a
prompt, output, environment or path. Existing and non-startup records use v1. A startup
failure with a known owner operation uses v2 and adds `startup_step`: `writer_attach`,
`writer_ready`, `intent_upload`, `raw_ready`, `backend_preparation`, `child_spawn`,
`not_started`, `spawn_publication`, `initial_input` or `started_reply`. The step names
only the owner's in-flight operation, not a durable transition or child-presence claim.
`writer_attach` means the link was already uncertain immediately after custody; later
Ready errors use `writer_ready`. Raw readiness may include a writer that has not read
the uploaded intent yet. Both sides of Spawn publication use `spawn_publication`.
The writer prints its tag line
(`harflow-writer-cause: <tag>`) on stderr before it retains; the owner recognises only an exact
line within the first 4096 bytes of that stream. A failed write is not retried and only prints
`harflow-owner: retained cause not recorded`; diagnostic lines are one non-blocking write that
ignores a closed or full pipe. The file is never public.

Caller-policy order of the dispatcher: admission, preflight, then the state root is classified
without a lease with the same `classify_root` the reads and `state-inspect` use, inside one
classify-acquire loop:

- A missing root, or an empty one (nothing but this engine's own regular `store.lock` and
  `io.lock`; one predicate, `root_is_empty`), has no recorded participants. The caller is observed
  once more, equal to the admitted one, and the root is created or, for an existing empty root,
  initialized in place under both exclusive leases. The classification is made again under those
  leases (the identity of the directory is checked too). Only a refusal found there is final.
- A marked store is opened and inventoried against the caller. One without its `task_dataset` row
  (an initializer that crashed before publishing it, or is about to) gets the row from this run,
  through the same idempotent write the initializer uses: the existence check is the first
  statement of the transaction, so a racing initializer and run leave exactly one row and neither
  fails.
- Any other root is refused as `state_incompatible` with the reason `state-inspect` reports
  (`unmarked_nonempty` for a stray file, the other engine's lock names or its legacy layout,
  `invalid_marker`, `foreign_store`, `newer_store`, `unsupported_layout`, `recovery_interrupted`,
  `infrastructure_unavailable`, and, only as a race, `unsafe_root`), with the same `data` fields the
  reads give. `missing_root` cannot occur: a missing root is created.

Every lease or write that is `Busy` is retried every 5 ms until the cutoff, the 15-second command
deadline less `LAUNCH_RESERVE` (5 s). The reserve only keeps the pre-T0 retries from running up to the
deadline. After T0 the ctl waits for the whole launch (owner spawn, send and reply) until `T0 + 35 s`,
the owner's 30-second startup budget plus 5 s for its spawn and exec latency, so the worst case before
exit 3 is about 15 s + 35 s. A launch the owner completes after that is reported as unknown (exit 3);
the owner may still publish a running task and then retains, as for any lost acknowledgement. A busy `io.lock` is part of that:
the run's store open and its T0 commit retry the acquisition every 5 ms, before any effect, until
the same cutoff (`WriterOptions::with_io_cutoff`), so a sibling run's commit never turns this run
into an unknown outcome, and no poll outlives the cutoff. While it polls, the open holds a shared
`store.lock`, which lengthens an exclusive acquirer's wait; every exclusive acquirer already
retries. The owner's validation open and the task writer's open poll to the process's shared 30-second
startup deadline less a 1-second reserve. The owner counts that deadline from its own start and passes
it to every startup step through the Started send (entry, environment receive, writer spawn and attach,
ready wait, intent send and acknowledgement, backend preparation, agent spawn, the Spawn exchange,
initial input and Started; on the NotStarted branch also the writer settlement wait). The writer counts
its own 30 seconds from its start through the Spawn acknowledgement or the NotStarted reply. Everything
after those points keeps the 5-second steady-state deadline. After a lease `Busy`, and on a first look too, a lease-free
refusal whose reason a write in progress can explain (`unmarked_nonempty`, `invalid_marker`,
`infrastructure_unavailable`) is not final while an initializer may be active, because a root
mid-initialization looks like a stray one without the `store.lock` holder. The run probes the root:
no `store.lock` means none can be active and the refusal stands (nothing is created); a held one is
waited for; one that can be taken exclusively is classified again under it, and that refusal is final
at once, so a crashed initializer gives a prompt `unmarked_nonempty` and not `state_busy` at the
cutoff. A refusal built from a fully parsed marker is final at once. At the cutoff the result is
`state_busy`, and an explicit check before T0 refuses with `state_busy` when less than the reserve is
left, so T0 is never attempted on an exhausted deadline.

A `Busy` or `DeadlineExceeded` from the T0 preparation itself is also `state_busy` (and no launch
intent exists). Such an error arises only before the transaction begins: from the `io.lock` or claim
acquisition, from SQLite's `BUSY` during the read-only qualification (`scan.rs`, mapped to `Busy`), or
from the deadline checks before the commit. Everything after `BEGIN` on this path is `Sqlite`, never
`Busy`, and any other failure of the preparation stays an unknown outcome.

A marked store that is broken (one of the reasons a write in progress could explain) while a live
holder keeps the shared `store.lock` makes `run` wait to the cutoff and answer `state_busy`, then
resolve when the holder exits; reads answer `state_incompatible` promptly.

Residual race: if the directory at the path is swapped between the host's identity check and the
lease acquisition, `store.lock` and `io.lock` may be left in the swapped directory, followed by
`Replaced` and `invalid_params`. This is the same unavoidable path-based bound as the one noted
in `maintenance_copy`.

Rust-engine guarantee (not given by the Python engine): `run` answering `state_incompatible` with
a `data.reason`, or `state_busy`, means the refusal happened before T0. Caller admission and
preflight ran, but there was no inventory write, launch reservation, launch intent, record, T0,
probe or spawn, and no task exists. `RunFailure::State` is built only from the classify loop's
refusal. The reasons are `unmarked_nonempty`, `invalid_marker`, `foreign_store`, `newer_store`,
`unsupported_layout`, `recovery_interrupted`, `infrastructure_unavailable` and the race-only
`unsafe_root`. A `state_incompatible` without `data.reason` is not a definite refusal. Storage
errors after classification stay `invalid_params` with a specific, path-safe text naming a coarse
kind (replaced, fenced, commit lost, WAL missing, newer schema, recovery interrupted, invalid
root, incompatible store, foreign store, unsupported layout, limit exceeded, unavailable);
`refused()` text is only for `admit` and `preflight`. A refusal at these steps creates no root
beyond the two lock files of an empty root and writes no T0 or spawn. A change seen only at the
final observation before T0 refuses without T0 or spawn, and may leave an initialized empty root.

A fenced capture may record a previously absent CLI session ID with its
running header and status projections. The owner supplies the projections and
a validator. The transaction commits them together with the typed session ID,
capture progress, events, and quota evidence. Settlement repeats the recorded
optional ID.

A launch that uses this port must preflight projection size with a UUID-sized
ID, publish the first ID once, and suppress repeated reports before sending
another capture. A refused capture poisons the production writer. A resumed
thread with a different reported ID fails the run.
