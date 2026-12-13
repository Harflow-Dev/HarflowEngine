# Task-list invalidation

The experimental Rust `harflow-ctl task-list-watch --json` command is wired on macOS
arm64 and advertises `task-list-watch.v1` through the existing store-backed host
gate. Other platforms do not advertise it. The [E2-W receipt](migration-receipts/E2-W.md)
records the capability evidence and remaining qualification gates. The
[read session](store-read-path.md) holds a
shared `store.lock` lease for the whole wait. Each poll uses a short read transaction
and leaves `io.lock` available to the writer. HarflowMCP owns the canonical contract
until accepted O04. The [R02-W receipt](migration-receipts/R02-W.md) records the
original store and consumer foundation.

## Exact adopted contract

Corrected HarflowMCP0.0.10 source
`8a936de61b5f9f2fdff671b65b5384259267350b` supplies the selected
[task-list-watch.v1 spec](https://github.com/Harflow-Dev/HarflowMCP/blob/8a936de61b5f9f2fdff671b65b5384259267350b/docs/contracts.md#task-list-invalidation-wait-task-list-watchv1).
The entire207-fixture bundle is vendored, manifest
`ceb336216b8e5b0938f101b2a8b2ba5f85e3d939e281c446461499a2ae5c4906`.
[Consumer provenance](../tests/fixtures/contracts-v1.provenance.json) records every
old/new hash and classification. Prior199-fixture receipts remain historical.

The canonical operation is one ctlv1 invalidation wait, not a daemon, transcript or
MCP tool. The wait is 0 to 30 seconds and defaults to 30. An invocation without
`--cursor` returns a baseline without waiting. The cursor is limited to 2,048 UTF-8 bytes,
and the Rust success document is limited to 16 KiB including its trailing newline.
States are baseline/changed/timeout/reset/unavailable. Every non-unavailable result
has a nonempty next cursor; unavailable has null cursor. Reset/unavailable require
a bounded reason; the other states omit reason. Unknown additive fields survive
consumer parsing without becoming facts.

Changed signals an admitted publication, including conservative false positives.
Timeout means no producer invalidation was observed under established continuity;
it does not establish unchanged headers, owner liveness, execution or terminal facts.
Consumers must still reconcile public lifecycle deadlines. Malformed/wrong-scope/
wrong-root cursors refuse as task_list_watch_cursor_invalid. A different epoch resets
with epoch_changed; a future revision resets with discontinuity. Cursors are hints,
not authentication, authorization or evidence of task state.

## Atomic Rust publication boundary

The schema3 stage introduced one task_watch_meta row (singleton1, version1,
revision0) in the exclusive root initialization transaction. Current fresh roots
use schema 7 and retain this row. Root generation is its epoch.
Older/future roots refuse, with no automatic upgrade, reader initialization,
reset or repair. The selected fresh schema requires canonical lowercase32hex store
generation in marker/database, exact UTF8 byte length checked before allocation.
Embedded-NUL suffixes and noncanonical source generations refuse without rewrite.

Admitted task metadata and watcher revision share the SAME short SQLite IMMEDIATE
transaction. A task_headers replacement advances revision before commit, under the
existing cooperative I/O gate. Abort or precommit process death publishes neither;
postcommit response loss retains both. Revision exhaustion refuses and rolls back
rather than wrapping or silently changing epoch. WAL/FULL/foreign keys, manual
checkpoint policy remain unchanged; open/recover/probe qualify in place with no size cap (E2-A A1a). Public ctl reads instead use the [read session](store-read-path.md).

No persistent open-PID fence or begin/end token API exists. The exact lexical SQLite
transaction owns publication; observers cannot finish it. A live uncommitted writer
exposes no changed facts and no revision, so timeout before its eventual commit is
safe. A later wait from the retained cursor observes the commit. Python needs
pre/post file fences because metadata replacement and catalog transactions are not
one atomic write; those private mechanics are not copied into Rust.

Every writer commits through the single `Store::write` path (see the commit path in
[storage-protocol](storage-protocol.md)). The table is derived from the production call graph
(`hf-host` `task_runtime/{writer,bootstrap,control}`, owner capture, ctl task control) and is
exercised by `tests/task_watch_tests/writers*.rs`. "Header-visible" means a change to anything
the `list`, `task-list-page` and `status-batch` reads serve: `task_headers`, `task_facts`,
`task_processes`, the owner joined from `lifecycle_records` and `ownership_records`
(`statements.rs`: `phase IN(2,3)`, `o.revision=phase+cancelled`, `l.revision>=o.revision`, no
release proof), the chain stop (`chain_stops`, status-batch `stop`) and the artifact manifest and
items (status-batch artifact summary). A task record that exists, valid or not, makes
`lifecycle_write::persist` publish; a commit with no task record never does. The storage tests
also compare the served projection (`record_with_stop` plus the manifest summary) before and
after each no-publish step.

| Writer | Header-visible | Verdict |
| --- | --- | --- |
| publish_launch_spawn (first public task record) | yes | Publishes: generation and revision. |
| publish_task_terminal | yes | Publishes: generation and revision. |
| apply_lifecycle, apply_lifecycle_events, adopt_cancel_request | no | Allowed false positive: publishes through `lifecycle_write::persist` once a task record exists, though evidence is not served; before one exists (owner claim) it publishes nothing. |
| ownership_cancel, ownership_release, ownership_record_spawn, ownership_record_acceptance | yes, on a lifecycle-linked task | Gap fixed: they change the served owner (the join predicate) and previously committed with Nothing. `ownership_record_acceptance` moves the ownership revision past the lifecycle revision; the others set a cancel flag, a release proof or the phase. They now publish a revision when the operation is linked to a task record (`lifecycle_write::publish_if_linked`). No production caller exists today (`OwnershipService`/`OwnershipPort` are not constructed outside hf-application; the only `OwnerPort` user is the hf-host fixture capture), so this closes a latent gap on a public `Store` seam. Unlinked operations publish nothing. |
| ownership_prepare, ownership_claim | no | Out of watch scope (before any task record; fixture capture only). Production launches reach the same ownership rows through `apply_lifecycle`, `publish_launch_spawn` and `record_launch_acceptance`. |
| prepare_launch_intent, record_launch_not_started | no | Out of watch scope: reservation and launch row only; pending launches are excluded. |
| record_launch_acceptance | no | Out of watch scope: it touches the join predicate, but raises the lifecycle and ownership revisions together, so the owner stays served with the same value (tested). |
| request_task_cancel, request_cancel | no | Out of watch scope: cancel request row only (tested). The header changes at the terminal publication. |
| capture_begin, capture_publish, capture_finish | no | Out of watch scope: capture namespace (tested on a linked task). |
| conversation_enroll, conversation_apply | no | Out of watch scope: private conversation namespace. |
| append_event, append_events | no | Out of watch scope: event log namespace (tested). |
| apply_batch (operations), put_launch_attempt | no | Out of watch scope: generic records and pending launch row. |
| ensure_task_dataset | no | Out of watch scope by design (`runtime_init.rs`): the INSERT branch creates the empty dataset row without publishing (tested: no revision change); an existing row is a no-op. |
| create_task, republish_header | yes | Test-only (no production caller); both publish. |
| register_artifact | yes (status-batch artifact summary) | Publishes generation and revision in the same transaction as an appended item (`Publish::GenerationAndRevision`); a duplicate, a guard refusal and every other refusal roll back and publish nothing. Production path of `harflow-ctl register-artifact`. |
| put_chain_stop, remove_chain_stop | yes (`stop`) | Test-only today; does not publish; must publish before any production use. |
| prepare_lifecycle | yes, it creates a task | Test-only legacy foundation; publishes with the task it creates. Classified by code, not driven by a test. |
| replace_task_fixture, add_task_fixture, damage_task_fixture | yes | Test-only fixtures; republish headers and advance revision atomically, even for identical bytes. |
| replace_artifacts_fixture | yes (artifact summary) | Test-only fixture; does not publish. |
| replace_launch_fixture | no | Test-only fixture; pending launch rows only. |
| remove_event_log_fixture, event/prompt fixture DML, create_storage_participant | no | Test-only; separate namespaces. |
| maintain_wal, maintain_wal_with | no | Maintenance commit, no task data. |
| Task/status/list reads and watch observations | no | Read only; no revision, lease or fence writes. |

The audit found one gap, `ownership_cancel`/`ownership_release` on a linked task (fixed above).
The two writers above marked "does not publish; must publish before any production use" are test-only.
Persisted lifecycle observation, pending launches, continuation reservations and read-side
liveness stay excluded below.

Current task header/status/observation fields are stored fixture metadata. They are
not dynamic OS liveness overlays. Pending launches, continuation reservations and
read-side liveness reconciliation remain excluded. Rust borrows no legacy-writer
exception: every currently admitted task metadata writer participates. Uncooperative
raw database writers remain unsupported; this is not broad R04 corruption coverage.

## Authority, qualification and waiting

TaskWatcher is constructor-injected. It prepares authority before any repository
work and admits only explicit Global direct-fixture authority. Preparing, blocked
or managed Closed scopes refuse before root access or cursor decoding. This grant
is not real OS caller/lineage verification. WatchSession is a trusted internal
repository port, not an independently authorized public operation.

Qualification precedence is authority, wait validation, root qualification, cursor
decoding, source observation. Missing root returns unavailable/state_missing even
with a malformed cursor and creates nothing. A present unmarked/foreign root or
missing ownership infrastructure refuses as incompatible; ownership contention is
StateBusy. Watch-source malformed/unavailable observation returns unavailable/
observation_unavailable. Cancellation and caller deadline are distinct errors and
never successful empty timeouts.

Each operation opens one `ReadSession` (shared `store.lock` lease, no `io.lock`, no
`quick_check`, no size cap) and holds it, with its lease, until the operation ends.
Setup uses at most two seconds of admission budget, bounded by the caller deadline;
lease or SQLite contention during setup retries every 50ms until that setup deadline and
is then StateBusy. The seam itself reports an empty or own-lock-only root as StateIncompatible; ctl
classifies such roots first and answers `unavailable/state_missing` (C4). Any other open refusal follows the read path's mapping: an unmarked,
foreign, newer, recovering or `-wal`-less root is StateIncompatible. Wait ceiling starts after root
qualification and decoding but remains within the overall wait+two-second/caller
budget. Every poll is its own read transaction with at most 50ms of SQLite admission/busy budget,
not the full30second wait; no transaction is open between polls. A poll that meets
contention (a busy lease or raw SQLite busy or locked, classified by the read path's
`ReadRefusal::Busy` rule) or overruns its own budget before the operation deadline is retried at the next
poll; only running out the operation deadline ends the watch, with DeadlineExceeded (the caller gate reports it
as `state_busy`; only qualification returns StateBusy directly). Sustained slow I/O, where every poll
exceeds its 50ms budget and is refused and retried, therefore ends in `state_busy`: a known limitation. Poll-time
unreadable files and non-contention SQLite or I/O failures, a malformed watch row and a store
replaced during the wait are `unavailable/observation_unavailable` (Python reports a replacement as
`reset/discontinuity`; this is a recorded difference); other store refusals are
StateIncompatible. A `timeout` is returned only after a successful poll that started at or after the
ceiling (a poll straddling it triggers one more); polls that keep failing past the ceiling continue to
the operation deadline and then end with DeadlineExceeded. `StateIncompatible` carries the
`StoreFailure` the read path reports for the underlying error (`hf_storage::store_failure`, the one
mapping shared with the snapshot reads), at qualification and for poll-time incompatibilities.
`InvalidCursor` carries the contract owner's message (`task_watch::cursor_message`: size, base64
JSON, field and root-mismatch texts). Cancellation/deadline checks follow blocking work and
cursor encoding, before returning a result.

## Caller gate

`hf_application::ctl::task_reads::task_list_watch` is the one production entry. Its order is: usage
(`wait_seconds` above 30), environment markers (any present marker, empty included, is
`agent_caller`; before the root, as in `statistics`), root classification (an absent root or one
holding only this engine's lock files answers `unavailable/state_missing` without opening
anything; a refused root is a state error), the session open, then in one snapshot of that session
the root-wide damage check and the lineage detection (`DirectOnly`, complete family), and only then
the wait. `GateAdmitted` is a private token that gives `TaskWatcher` its `Global` authority after
the gate. A cursor is decoded only after the gate, so an invalid cursor on a missing root is
`state_missing`.

The gate and the watch share one session. `WatchOpenPort::open` opens the shared lease once;
`WatchSessionPort::with_snapshot` runs the gate in a read transaction that closes before it
returns, and the session, as `TaskWatchPort`, then runs the wait with one short read per poll. The
session is bound to the store it opened: a root replaced between the gate and the first poll, or
during the wait, ends as `unavailable/observation_unavailable` and is never watched under the
first store's authorization. `hf_storage::WatchSession::open` provides the session
(`OpenWatch::snapshot`, and `OpenWatch::watch`, also its `TaskWatchPort`; `WatchSession::execute` is a
one-shot open-plus-watch for fixtures). The macOS arm64 host adapter holds the
opened session across both the gate and the wait.

The damage check is kept. Damage refuses as `caller_undecidable`, matching Python's lineage scan: the
contract owner's caller detection reads every `*.meta.json` document (`lineage._candidates`, then
`store.scan(...).require_complete()`), so any unreadable one, terminal or not, refuses before ancestry
is looked at. Rust's root-wide `damaged()` also trips on incomplete dataset coverage flags
(discovery, ownership, source), which Python has no counterpart for; that is a recorded difference.
Rust's `ReadError::Damaged` maps to the same code on a direct-only path; only an environment marker,
checked first, still answers `agent_caller` over damage. The CLI uses the canonical
command-specific refusal prefix with the existing Rust reason text.

| `WatchError` | Read result |
| --- | --- |
| `InvalidCursor(message)` | `task_list_watch_cursor_invalid` with that message |
| `StateBusy`, `DeadlineExceeded`, `Cancelled` | `state_busy` |
| `StateIncompatible(failure)` | the failure's `state_incompatible` envelope |
| `ControlUnavailable` | `unavailable/observation_unavailable` |
| `Preparing`, `Refused` | `caller_undecidable` |
| `InvalidWait` | invalid params |

One operation deadline, `start + (wait if cursor) + 2 s` computed once before setup, bounds the open,
the gate snapshot and the wait; the use case and `OpenWatch::watch` take it as given and never
recompute it from a later start. The CLI also caps open and gate setup at two seconds and enforces the 16 KiB
document bound.

Setup contention (the lease or SQLite busy or locked, classified by `ReadRefusal::Busy`) retries
until the setup deadline and then is `StateBusy`; a store replaced while opening is also `StateBusy`
(no cursor has been issued yet, so retrying is correct, unlike a mid-wait replacement); poll-time contention retries to the operation
deadline. Qualification-time store errors use `store_failure`; only poll-time unreadable files and
non-contention SQLite or I/O failures, and a store replaced mid-wait, are
`unavailable/observation_unavailable`.

Source reads project at most two rows of integer scalars, with type checks before
allocation. They do not scan task headers or recursively snapshot catalog JSON.
Routine root/identity qualification and source binding checks still occur on every
poll, as for any read session. No memory/RSS,
scan throughput, p99 or scale qualification is inferred from these structural bounds.

The session drops its read transaction before waiting and keeps only its shared lease. An
exclusive recovery or initialization waits for that lease to be released until its own deadline,
then reports StateBusy. RealWatchControl has a
cloneable shared cancellation flag and Condvar. Spurious wakes remain inside its
absolute-target loop; within one waiting operation, source polling is at most once per50ms, with no background
thread or queued late work. Injected controls must honor the same wait-until
contract. Root replacement during a retained wait yields unavailable rather than
timeout; a fresh qualified operation at the same path resets the old epoch. A truly
different selected root refuses the foreign cursor.

SQLite, filesystem and kernel calls are synchronous/nonpreemptible. Admission
budgets do not claim hard wall-clock preemption of arbitrary kernel/filesystem
stalls. Contention, cancellation and uncertainty never become unchanged facts.

## Consumer mapping and busy refresh

WatchJsonCodec emits bounded padded URL-safe-base64 JSON; it decodes padded base64 in either the URL-safe or the
standard alphabet (including a mix, as Python's `b64decode(altchars=b"-_", validate=True)`) and refuses unpadded input. The JSON carries v1, fixed scope, root
hash, epoch and signed-range nonnegative revision. The root digest reveals no path.
Known fields and scalar types are strict; bool is not integer. The representation
is opaque producer detail, not a public credential format or Python persistence.

WatchPermit qualifies one version-info data document and is consumed once for one
watch response. It validates stable product line, ctl/version-info formats and
watch capability, selected root and configured platform. Unknown additive
capabilities are tolerated. This pure data qualifier does not perform an actual
fresh OS invocation, bind HOME/environment/cwd/executable identity or authenticate
a runtime. Future host/client integration must supply that fresh per-operation
probe and qualify public authority. The16KiB handshake parser ceiling is a local
bounded parser limit, not a new canonical version-info limit.

ConsumerState permits no first snapshot until baseline (or a fresh reset boundary)
has been retained. It keeps one wait in flight, stores each next cursor BEFORE
queueing refresh, and coalesces invalidations received while refresh is busy. Timeout
queues lifecycle reconciliation AND snapshot refresh; a later invalidation cannot
erase that work. Unavailable/failed waits require rebaselining and reconciliation.
Actual public snapshot/lifecycle operations remain caller responsibilities.

The result encoder takes an explicit stable product version. Tests can use the
canonical Python fixture version or the then-current experimental Rust0.0.1; the encoder does
not relabel the Rust runtime0.0.10 or advertise support.

## Dependency and retained gates

Only hf-interfaces adds exact base64=0.22.1, default features disabled, alloc only,
MIT/Apache-2.0 with no normal transitive dependencies. Archive SHA256
`72b3254f16251a8381aa12e40e3c4d2f0199f8c6508fbecb9d91f575e0fbb8c6`
is matched to the registry and Cargo.lock. Existing storage-only sha2 computes the
root key; domain remains serialization/effect free. No new native/async runtime or
global tool is installed.

The macOS arm64 `run_real_watch` integration test exercises the public CLI and
ordinary Rust owner and writer against a scripted local agent in private scratch.
It checks a gated terminal publication and requires 20 separate observations of
output growth while a watch that had opened the store was still pending. It also checks
settled timeouts, cursor refusals and resets, caller markers, and missing and
lock-only state. The `task_watch_roundtrip` and `task_watch_process` fixtures
provide internal storage and process evidence. The independent Python lifecycle
and authority cases passed against the corrected canonical source pinned in the
[E2-W receipt](migration-receipts/E2-W.md). That receipt separately tracks the
comparative check against the exact Rust development executable. Advertisement
does not qualify a released artifact, a selected client runtime or client adoption.
B2c capture durability/lifecycle, R04 faults, B10/B11/B17 and R14 acceptance remain
outstanding. Corrected Python's owner-accepted mixed-legacy-writer exclusion applies
only to that temporary producer; it is not permission to weaken Rust continuity.

## Subsequent schemas

The separate [private capture/completion foundation](capture-completion.md)
introduced schema4; schema5 then changed the locking protocol. Current fresh roots
use schema 7 with typed task/process/prompt/artifact facts, launch receipts and chain stops
beside the existing task/event/watch tables. Schema 6 and schema5 reads refuse as
`unsupported_layout`, without upgrade or repair. The schema3 watch foundation above remains historical;
current publication still joins task metadata and revision in one commit.
