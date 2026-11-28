# Internal task-list invalidation foundation (R02-W)

This is an internal Rust store/wait seam plus consumer mapping, not a supported ctl
command, production task catalog or caller verifier. The scaffold remains
unsupported; `harflow-ctl` now provides read-only commands and advertises their
capabilities, but no watch command or `task-list-watch.v1` capability is available
until E2. The watch source is a [read session](store-read-path.md): it holds the shared
`store.lock` lease for the whole wait, never takes `io.lock`, and reads the revision in a
separate short transaction per poll, so a watcher neither delays the live writer's commits nor
holds back a checkpoint. HarflowMCP remains the canonical contract
owner until accepted O04. See the [receipt](migration-receipts/R02-W.md).

## Exact adopted contract

Corrected HarflowMCP0.0.10 source
`8a936de61b5f9f2fdff671b65b5384259267350b` supplies the selected
[task-list-watch.v1 spec](https://github.com/Harflow-Dev/HarflowMCP/blob/8a936de61b5f9f2fdff671b65b5384259267350b/docs/contracts.md#task-list-invalidation-wait-task-list-watchv1).
The entire207-fixture bundle is vendored, manifest
`ceb336216b8e5b0938f101b2a8b2ba5f85e3d939e281c446461499a2ae5c4906`.
[Consumer provenance](../tests/fixtures/contracts-v1.provenance.json) records every
old/new hash and classification. Prior199-fixture receipts remain historical.

The canonical operation is one ctlv1 invalidation wait, not a daemon, transcript or
MCP tool. Wait is0..30seconds (default30 in a future host; ignored without cursor),
cursor at most2048 UTF8 bytes and whole success document at most16384bytes.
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

Every row below commits through the single `Store::write` path (see the commit path in
[storage-protocol](storage-protocol.md)); its publication variant is the participation named in the row.

| Current path | Participation |
| --- | --- |
| replace_task_fixture | Republishes task_headers and advances revision atomically, even for identical bytes. Pending values in that whole replacement do not make it a pending-only operation. |
| add_task_fixture / damage_task_fixture | Changes task metadata, rotates the paging dataset generation and advances revision in the same transaction. |
| replace_launch_fixture / put_launch_attempt | Write only launch_attempts and advance the paging dataset generation; no task metadata invalidation. A launch may share its id with an ordinary record (the record wins); duplicate launch names refuse atomically. |
| put_chain_stop / remove_chain_stop | Write only chain_stops; neither the paging generation nor task metadata changes. |
| Task/status/list reads and watch observations | Read only; no revision/lease/fence writes or observation-side publication completion. |
| Stored event fixture DML | Separate namespace; no task metadata publication. |
| Prompt blob / artifact manifest fixture DML | Separate namespace; no task metadata publication. |
| B1/B2 ownership/claim/cancel/release and generic fixture_records | Separate namespace; no task metadata publication. |
| Future production lifecycle/catalog writers | Not implemented. Must join the same atomic metadata/revision commit before watch coverage can be claimed. |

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
poll; only running out the operation deadline ends the watch, with DeadlineExceeded (ctl reports it
as `state_busy`, C3; only qualification returns StateBusy directly). Sustained slow I/O, where every poll
exceeds its 50ms budget and is refused and retried, therefore ends in `state_busy`: a known limitation. Poll-time
unreadable files and non-contention SQLite or I/O failures, a malformed watch row and a store
replaced during the wait are `unavailable/observation_unavailable` (Python reports a replacement as
`reset/discontinuity`; this is a recorded difference); other store refusals are
StateIncompatible. A `timeout` is returned only after a successful poll that started at or after the
ceiling (a poll straddling it triggers one more); polls that keep failing past the ceiling continue to
the operation deadline and then end with DeadlineExceeded. The seam currently discards the underlying
error when it reports StateIncompatible; C3 must give `WatchError` a payload and preserve it, at
qualification and for poll-time incompatibilities. Cancellation/deadline checks follow blocking work and
cursor encoding, before returning a result.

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

Actual supported watch CLI, fresh caller/runtime qualification, production task
catalog writers and client adapters remain gates before capability advertising.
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
