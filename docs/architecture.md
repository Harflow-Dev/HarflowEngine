# Architecture

hf-domain owns pure values; hf-application owns ports and use cases and depends only on domain. hf-storage provides the internal fixture foundation described in [storage foundation](storage-foundation.md); hf-backends contains diagnostic fixture construction without a production runtime and hf-platform owns bounded process/channel adapters. hf-interfaces maps transports. hf-host composes adapters. hf-contracts is deliberately empty: canonical schemas remain in HarflowMCP. hf-architecture is build-time tooling only. Backend execution and client-registration adapters remain conceptually distinct. On Linux, `hf-platform` provides the `flock` lease and the `/proc` process identity and view adapters ([process primitives](process-primitives.md)), and the Linux store-backed reads (see below) compose them. On Linux, `hf-platform` also provides the descriptor-relative state-root observer and recovery inventory walk (the same no-follow `openat` and `fstatat` implementation as macOS), so `state-inspect` reports the same classifications and recovery proposals on Linux and macOS, and `state-recover` is served on Linux too, on its own gate (`CtlServices::recovery_supported`, independent of the store-backed reads): the archive and recovery-filesystem adapters, the descriptor inventory helpers and the no-overwrite rename (`renameat2` with `RENAME_NOREPLACE`) are plain POSIX, and the process identity port is `SystemIdentity` (`MacIdentity` on macOS arm64, `LinuxIdentity` on Linux). The Linux guarantees and limits are in [Linux recovery](linux-recovery.md). The path-based observer fallback (`state_observer/path_based.rs`) now serves Windows only and is untested. Raw `stat` widths that differ by target (`mode_t`, `dev_t`) go through the crate-internal `hf_platform::ctl::stat_conv` helpers; the signed device identity is `st_dev as i64` on every target. The binaries are harflow-engine-scaffold, harflow-ctl and harflow-setup (hf-host) and the private tools hf-architecture and hf-fixture-seed. harflow-setup serves the read-only `--status` path on macOS and Linux (see [setup](setup.md)); its client registry, selection and inspection rules live in `hf_domain::setup`, its port and use case in `hf_application::setup`, its decoders, argument parser and rendering in `hf_interfaces::setup`, and its `PATH` search, file and bounded-process effects in `hf_platform::setup` (Unix), composed by `hf-host`. hf-interfaces adds the `toml` crate, parse feature only, for Mistral Vibe's and Codex's configuration. The scaffold's default invocation prints an unsupported diagnostic and reads/writes no engine state. harflow-ctl exposes advisory plain `backends` on Unix (Claude executable presence on PATH only, without launching it or opening a store; `--json` is refused and no capability is advertised), and the public observer/read surface: `version-info` and `state-inspect` (a lease-free observer that opens no SQLite database and never creates anything) everywhere (the descriptor observer and recovery inventory run on macOS and Linux), and on macOS arm64 and Linux the store-backed reads `list`, `status` (with `--brief` and `--observer-parent`), `status-batch`, `task-list-page` (including successor discovery), `task-events`, `task-prompt`, `recovery-activity`, `interaction-events`, `statistics-page`, `task-list-watch`, `task-pending-page` and `task-pending-status`, with `task-artifacts` beside them on macOS arm64 only (a separate task-control gate, `CtlServices::control_supported`, covers `run`, `resume`, `register-artifact` and `task-artifacts`; Linux gets them in later slices). On Linux the reads compose `FsRoots`, `SnapshotStore`, the `/proc` process view (`ProcProcessView`, where macOS uses `PsProcessView`) and the `/proc` parent identity for `--observer-parent`; the composition per platform lives in `hf-host/src/ctl/reads_host.rs`. The reads classify the root with the same observer first, open the store only through the read session under a shared lease, create nothing, including for a missing root. Ordinary reads run inside one snapshot. The watcher uses separate short transactions on one session. Authority-gated reads apply the caller gate of `hf_domain::ctl::caller`, whose named switches (`REFUSE_UNRESOLVED_AGENTS`, `MISSING_ROOT_READS_EMPTY`, `LINEAGE_AUTHORIZES_OWN_ARTIFACT_REGISTRATION`) are the only places the owner decisions on unresolved agents, missing roots and artifact registration are encoded; the admitted class is `NoAgentDetected`, never a human credential, and lineage stays deny-side evidence everywhere except one place: a lineage-verified standalone task identity may register artifacts for that task only (`register-artifact`, owner decision 2026-12-13, [decision note](decisions/P01-register-artifact.md)). `register-artifact PATH --kind {screenshot,log,report,other} [--note TEXT] [--json]` is the one mutation that agents use: it decides the caller from the process's own ancestry over one store snapshot (every related recorded task counts; the nearest ancestor wins), judges the path against the task's recorded repository only, observes the file through no-follow descriptors, and appends in one transaction that decides the caller again from its own view and publishes the task-list watch revision with the append. It is not a read: it opens the store writer and commits, only on macOS arm64, and it creates nothing on a root that holds no store. harflow-ctl advertises `ctl.v1`, then `setup.v1` wherever the Unix setup host is compiled (the independent `CtlServices::setup_supported` gate), then `version-info.v1`, plus `task-pending-launch.v1`, `task-successors.v1`, `task-list-watch.v1`, `task-event-page.v1`, `task-prompt.v1`, `task-continuation-stop.v1`, `interaction-events.v1` and `statistics-page.v1` on macOS arm64 and Linux, `task-artifacts.v1`, `task-cancel-intent.v1` and `run-background-requirement.v1` on macOS arm64 only (the control gate), and `state-recovery.v1` immediately after `version-info.v1` on macOS arm64 and Linux (Linux lists 12 names). The public `state-recover --operation-id OP --confirmation-token TOKEN [--json]` path on that platform composes explicit confirmed recovery under the original MaintenanceSession; unsupported platforms refuse it as `invalid choice`, exit 2. Other unimplemented paths also answer `invalid choice`, exit 2. `mcp-allowlist --backend B [--json]` is served on macOS and Linux (and unix generally) without a store: its harness table, entry rules and texts live in `hf_domain::mcp_allowlist`, its port and read use case in `hf_application::mcp_allowlist`, its argument parser and rendering in `hf_interfaces::ctl`, and its file, `PATH` and bounded `opencode --version` effects in `hf_platform::setup`, composed by `hf-host` (see the [P28d receipt](migration-receipts/P28d.md)); `--allow` and `--remove` pass the worker-marker gate (`hf_application::worker_marker`, shared with the cancel, resume and workflow mutations) and are then refused as `human_only` until positive human verification exists, creating, reading and probing nothing. On targets without unix process support the command answers `allowlist_error` "unavailable on this platform", exit 1. Its code lives in a `ctl` module per layer and may not name the private fixture modes below. R14's target is macOS arm64; Linux (W02) is ported slice by slice and its CI runs the Linux adapters and the Python tests that no longer carry a macOS marker, and Windows (WIN02) CI covers platform-independent code only; the Windows CI job is build-only (check and clippy on library and binary targets) and Windows test parity is unmeasured.  Explicit private fixture modes described below operate only on caller-supplied isolated Rust fixture roots.

Target files below 250 substantive lines and functions below 50 code lines. Enforced production maxima are 400 and 80. Changes must preserve constructor injection, explicit errors and bounded work. No compatibility or migration claim follows from a successful build.

The internal Statistics stream composition shares the ordinary caller gate,
projection and generation encoder. It seals one read snapshot before staging
bounded frames and releases the read lease before writing the dedicated pipe.
Capture and pipe output have separate deadlines. The stream shape is a draft
and is outside the advertised CLI capabilities.

hf-sys is the workspace's only `unsafe` boundary crate. It denies `unsafe_code`
and has two precisely pinned expectations: the unchanged macOS `read_into.rs`
sysctl statement and GNU/Linux `linux_spawn.rs` retained spawn statement. Only
hf-platform may depend on it, on macOS or Linux GNU; libc is its sole dependency
with the same target condition. The guard pins each file to one unsafe block and
one directly attached expectation, prohibits other unsafe forms and module
redirection, and allowlists the existing macOS reader/test plus the sole Linux
production caller `process/linux_spawn.rs`. The GNU wrapper uses libc's native
initialized file-action and attribute objects, checks return codes, destroys
initialized objects on all paths, and returns a retained PID even on a later
cleanup failure. GNU libc 2.34 supplies `addclosefrom_np`; `addfchdir_np` requires
2.29. Unsupported libc targets have no retained-child implementation or fallback.
See [Linux retained spawn](linux-retained-spawn.md).

Every other crate inherits `forbid(unsafe_code)`. The guard rejects macro
definitions in hf-sys and in-repo Cargo/rustc configurations that lower lint
levels. The pinned numeric stable toolchain is required. Environment RUSTFLAGS
and external Cargo-home configuration remain outside this check. Contents of the
two native boundaries remain a human-review responsibility. Outside hf-sys a
conservative text screen strips comments and literals before rejecting unsafe
forms and lint relaxations; it is defence in depth, not a whole-program proof.

The metadata guard enforces the exact member inventory, approved normal dependency edges (including tooling syn), no dev/build dependencies, inherited workspace lints (hf-sys excepted, as above) and all crates/tools Rust file sizes. Clippy enforces 80 code lines per function.

The domain guard parses every .rs file under hf-domain with syn. It rejects standard-library roots except the documented value-oriented modules option/result/cmp/clone/fmt/marker/string/vec/boxed/collections/iter/convert/default/mem/primitive. Direct and aliased fs/process/env/time/thread/OS imports are rejected before alias use. Root aliases, glob imports, extern crate, unsafe expressions, macros and attributes other than literal string documentation/built-in derives are rejected. This is conservative syntax enforcement, not semantic effect inference; adding external crates or macro expansion requires explicit policy revision. It does not claim whole-program purity for arbitrary future code.

Future execution must specify detached ownership, crash recovery, mutation uncertainty, bounded work and capability negotiation before implementation. Platform effects stay in hf-platform. Never introduce a second writer for Python-owned engine state.

The domain metadata check rejects build scripts and custom target source roots; only the conventional src/lib.rs library target is accepted. Documentation macros are rejected even inside attributes.

Inline modules gated by the exact #[cfg(test)] attribute are exempt from source purity analysis, allowing ordinary unit-test attributes and assertion macros. Out-of-line test modules and files named tests.rs receive no exemption. Production cfg modules and cfg_attr remain subject to the policy. Keep test-specific Clippy allowances inside the inline test module; production denies remain inherited. Non-domain crate roots allow unwrap/expect/panic only under cfg(test).

hf-storage also provides a read session that answers task and event reads from the real store read-only under a shared lease; it is specified in the [read-path design](store-read-path.md) and the [storage protocol](storage-protocol.md); the ctl reads listed above are its production callers, and the task-list watch source ([task-list watch](task-list-watch.md)) is built on it, holding the lease across a wait with one short read transaction per poll and never taking `io.lock`. The application `task_list_watch` use case runs the caller gate and the wait on one such session (`WatchOpenPort`, `WatchSessionPort`). The macOS arm64 and Linux ctl hosts compose those ports. Internal task-read values, ports, fixture queries and consumer-only mappings are
described in [task reads](task-reads.md). They are the internal seam beneath the ctl read
commands and add no host command of their own or production lifecycle verification.

Internal stored event paging and consumer-only mappings are described in
[event reads](event-reads.md). They retain fixture authority and observation
boundaries. The `task-list-watch.v1` capability is advertised only through the existing macOS
arm64 store-backed host gate. The [E2-W receipt](migration-receipts/E2-W.md) records
ordinary-writer evidence, the independent comparative prerequisites and the
remaining development, release and runtime qualification gates.

The macOS arm64 fixture-only [process primitives](process-primitives.md) retain
qualified direct-child handles and independent capture/exit evidence. They add no
detached owner, public execution capability or descendant-containment guarantee.

The [durable ownership foundation](ownership-foundation.md) adds isolated internal
intent/reservation/claim transactions and fenced observations. The original B1 stage selected
schema2; current fresh roots use schema 14 as described in the storage history below. No automatic upgrade,
detached runtime or public execution API is added.

The [private fixture owner handoff](owner-handoff.md) composes B1 with actual owned
fixture processes through bounded inherited channels. Fresh single-thread parent,
owner and fixed effect modes reject ambient environment/unexpected descriptors,
historically closed every Store handle before spawn and preserve reservations after uncertainty.
They do not qualify a general concurrent launcher, detached runtime, backend,
public lifecycle operation or durable capture/terminal ordering. No schema upgrade
or public capability is introduced by these private modes.

The [task-list invalidation foundation](task-list-watch.md) introduced
fresh schema3 roots and joins admitted task metadata writes to the same atomic
revision commit. It adds bounded waits and strict corrected0.0.10 consumer mappings;
the full207-case bundle is now selected with exhaustive provenance. That
foundation added no watch CLI, host composition, task catalog lifecycle or public
capability. Subsequent C4–C6 work adds the public host composition and
store-gated capability described in the [E2-W receipt](migration-receipts/E2-W.md).

The [private capture/completion foundation](capture-completion.md) extends that
fixed owner with synced raw bytes, fenced private offset/events and terminal
ordering. That stage introduced schema4; earlier schema3/2 descriptions record
their owning stages. It retains reservations and Unknown containment, and adds no
public runtime, restart adoption or R04 qualification.

The [read-only recovery observation foundation](recovery-observation.md) inspects
one explicit fixture operation using bounded private-copy snapshots and independent
identity/raw evidence. That stage preserved schema4 and adds no recovery intent, source
repair, process control, adoption, release or replacement authority.

The internal [R04-C concurrent launch slice](migration-receipts/R04-C.md) introduces
fresh schema5 roots to exclude old locking protocols, explicit application lease
ports, a shared platform record-lock coordinator and safe Darwin descriptor-allowlisted
spawn with sole-wait authority. Schema4 roots refuse without conversion. Store leases
can remain held across launch; historical fixture close-before-spawn rules are no
longer the concurrent isolation mechanism. Requested differing CWD is refused by
the safe seam. This remains internal qualification, not a production owner runtime
or new public capability. R04-B's policy recommendations were not accepted at that stage; see
the [owner-runtime candidate](owner-runtime.md) for the approvals that now govern.

The bounded [R04-D D1 owner foundation](migration-receipts/R04-D.md) retains a
stateful application OwnerSession and its narrow injected Store port across the
fixed helper lifecycle. Exact fenced transitions and permanent poisoning after
uncertain writes do not grant public caller authority. Raw-sentinel prewarming
respects R04-C's per-process descriptor cap. That stage used synchronous capture. The subsequent private
[output-drain design](owner-output-drain.md) moves only stdout/stderr to one bounded
reader while retaining persistence on the original owner main thread. Its finite
FIFO, sticky discard and immutable final observations preserve poison and terminal
ordering. Private cleanup settles reader and original child before root teardown;
indefinitely blocked main-thread storage still has no bounded shutdown guarantee.
Production caller/lifecycle budgets and later policy decisions remain separate gates.

The [owner-runtime candidate](owner-runtime.md) records the approved production
policies and private isolated-storage implementation boundaries. Synthetic model
inputs and fixed-helper mechanics do not qualify public execution or OS enforcement.

[Backend/OS measurements](backend-os-qualification.md) add only fresh-root
measurement adapters and explicit stock-route refusals; their observations never
become public execution authority.

The [offline Claude foundation](claude-offline-foundation.md) separates bounded
JSONL transport decoding, pure backend reduction, declared context correlation and
read-only owner observation. Synthetic completion evidence never admits a
production route or changes the fixed-helper launch contract.

The [prepared fixed-helper launch foundation](prepared-launch-foundation.md)
adds a distinct closed preparation and original-owner byte commitment, composed
with exact current raw-source validation. It preserves one-use handoff, claim CAS
and unknown-outcome boundaries. The linked real-Claude experiment is a proposal;
no backend dispatch or production admission follows from these private mechanics.

The private [live Claude authentication/egress probe](claude-live-auth-egress.md)
adds memory-only credential handling and a destination-locked CONNECT diagnostic.
It is a separate direct-child slice, not live-owner execution or a public backend
route. Its fake-token TLS gate remains unqualified, so its real-credential branch
has not run. The [decision](decisions/claude-live-auth-egress.md) records its bounds
and explicitly unqualified retry, billing and production guarantees.

The separate [two-tunnel fake-only TLS control](claude-two-tunnel-negative.md) is an
owner-approved bounded diagnostic. It adds no real-provider route, credential
access, public capability or production admission; its own receipt determines
whether the stricter negative-control evidence is qualified.

The private [R06-A conversation ledger](migration-receipts/R06-A.md) is an offline,
same-context, Queue-only fixture over injected ports and reserved `__r06/` fixture
records. It adds no delivery transport, public capability or production evidence
adapter. Every other route refuses before port I/O.

Store schema 11 adds independent permanent conversation bindings and bounded HFCQ1 ledger frames through the typed storage adapter; see the [P06 receipt](migration-receipts/P06.md). Schema 10 and older roots refuse without automatic conversion. Fixture records remain separate, and no public conversation operation or production admission is added.

Fresh schema 14 allows tasks without a session id and retains one bounded private quota fact in the same
fenced capture transaction as raw progress and normalized events. The retained
source proof verifies the exact LF extent and digest before SQLite; terminal
status and disclosure remain separate. See [private quota capture](private-quota-capture.md).

Store schema 12 adds a private [capacity-one resource ledger](resource-ledger-storage.md).
Its typed adapter plans bounded acquire, grant, final queue withdrawal and qualified
release transitions in the existing single commit path. Schema 11 and older roots
refuse without conversion. No public operation or runtime integration is added.

Store schema 10 adds `workflow_definitions` (one opaque document per ASCII case-folded name, exact binary lookup, catalog bounds of 10,000 definitions and 256 MiB, written through one immediate transaction on the single commit path); schema 9 and older roots refuse without automatic conversion. Store schema 9 added independent durable `cancel_requests`, with publish-none request commits and original-writer fenced adoption. Schema 8 and older roots refuse without automatic conversion. Request storage alone adds no public cancel command or signal path. Store schema 8 added fenced `lifecycle_records` binding task, operation, attempt and root generation, with an independent lifecycle CAS revision and durable execution observations. Schema 7 introduced `launch_attempts` and `chain_stops`; schema 7 and older roots refuse as `unsupported_layout`, without automatic conversion. Lifecycle evidence publication does not publish terminal status, EOF, settlement or release; that canonical projection remains a separate gate. Event/source publication requires an explicit `DurableCaptureAdmission` application port. This foundation supplies no production raw-capture adapter: real source identity, sync and known-loss admission remain an owner-composition qualification gate, so this source seam alone does not qualify T3.

The public workflow definition paths (`workflow-validate`, `workflow-list`, `workflow-get` on macOS arm64 and Linux beside the store reads, and `workflow-save`, `workflow-delete`, which parse everywhere, run on macOS arm64 and refuse everywhere else, Linux included, until slice L6; the write side of the catalog is the macOS-only `ops_write` and `store_write` modules) compose in the hf-host library module `workflow_catalog`, never under `src/ctl`. Reads apply the managed-read caller gate (`workflow_read_gate`), then run the application catalog use cases over one read transaction through definition-store adapters (`ReadStore`, `WriteStore`) that decode the stored definition document (envelope plus definition, `ensure_ascii=False` form) under one stored-read bound (`json_text::STORED`, depth 65, 4 MiB); an absent or empty root reads as an empty catalog and nothing is created. Mutations are the second ctl path that reaches a write-capable Store, after cancellation: `task_runtime::workflow_mutation` applies the cancel authority template (worker markers, a confirmed caller ancestry observed again before the write, and refusal when an ancestry link is a recorded task) before anything is created. Opening the root for a save shares the classify-acquire loop (`task_runtime::root_open`) with run admission; a delete opens only an existing store. A save draws its workflow id before touching the store, runs the application saver inside one immediate `workflow_definitions_write` transaction and refuses before writing when the document would not read back. `CommitOutcomeUnknown` is exit 3 and never retried. Ordering, bounds and refusals of the catalog are those of schema 10 above; backend capabilities are a provisional table (R12 owns the real one), and the `allowed_commands` grammar of claude and vibe is ported, while other backends refuse non-empty lists.

Store schema 6 added the typed fact tables for the read families (`task_facts`, `task_processes`,
`task_prompts`, `artifact_manifests`, `artifact_items`) beside the unchanged `task_dataset`,
`task_headers`, `event_streams` and `event_records`; there is no migration, and a schema 5 root was
refused as `unsupported_layout`. The `task_headers` header and status blobs remain the served bytes.
The fixture writers (`add_task_fixture`, `damage_task_fixture`, `append_prompt_blob_fixture`,
`replace_artifacts_fixture`, `append_event_record_fixture`, `truncate_event_log_fixture`,
`remove_event_log_fixture`, `replace_launch_fixture`, `put_launch_attempt`, `put_chain_stop`,
`remove_chain_stop`) are internal to hf-storage's fixture surface and unreachable from
`harflow-ctl`. `hf_interfaces::fixture_port` owns all JSON of the E1 conformance fixture port, and
the private tool `tools/hf-fixture-seed` (`hf-fixture-seed OP --root ROOT`, one JSON object on
stdin, one JSON value on stdout) implements its twenty operations over typed values (the last three, `stop_chain`, `add_launch` and
`add_invalid_launch_name`, write chain-stop markers and pre-record launch receipts).
Chain-root rule of `add_task` and `seed_world`: an explicit `chain_root` (null or text) is stored as given and
needs no predecessor; otherwise it is the predecessor's stored root, else the predecessor id, and a missing or damaged
predecessor refuses the operation (a predecessor named elsewhere in the same `seed_world` counts as present). The
explicit form is a superset of the Python adapter, which refuses it for a missing predecessor. It depends on
hf-domain, hf-application, hf-storage, hf-platform and hf-interfaces, adds no direct `serde_json` or
`sha2` edge, is not a dependency of hf-host and publishes nothing. The five `legacy_*` caller identity
states answer `{"supported": false}`. `hf_domain::timestamp` parses ISO 8601 instants with an offset
to microseconds and refuses naive values.


The internal [archive recovery checkpoint](migration-receipts/E2-B4-archive.md)
rechecks a confirmed inventory under the original maintenance exclusion, publishes
pending before its journal, and archives through BackedUp. Journaled retries use
recorded process identities without reopening SQLite. The macOS adapter uses the
exact approved rustix wrapper for descriptor-relative atomic no-overwrite moves;
file flushes and directory barriers remain explicit and fault-injectable. This
checkpoint remains available as an internal archive helper. The subsequent
[staged completion slice](migration-receipts/E2-B5-completion.md) initializes a
fresh store under the original maintenance exclusion, publishes its identity last,
then commits and reconciles a completed receipt. It adds no public ctl caller.

The public [B6 recovery composition](migration-receipts/E2-B6-public-recovery.md)
checks layout 2 before confirmation, qualifies lease-free historical receipts before
maintenance acquisition, and preserves admitted journal progress in typed application
failures. The host names only the approved MaintenanceSession recovery seam; its
initializer remains tied to the held session. No mutable Store is exposed to ctl.

The [task runtime transaction core](task-runtime-core.md) introduced private T0
intents, atomic observed-spawn T2 publication, separately admitted acceptance and
typed terminal projection. The experimental [first-run source checkpoint](migration-receipts/E2-first-run-source.md)
now composes public run admission with inherited same-binary original owner/writer
channels, raw-source admission, T2/T3 capture publication and T5 terminal projection.
Bounded successful root result text is display-only and must match committed
result evidence before terminal status projection; it never supplies execution
authority. Cancellation remains unavailable, no full-control acceptance is
recorded, and no execution capability is promoted. The first normal release fake
completion attempt refused at caller admission before creating its state root;
actual task completion, caller-anchor qualification, lifecycle acceptance and
production adoption remain unproved.

The caller observer now uses one injected evidence-source algorithm for production
and deterministic ancestry checks. Its shared deadline brackets every boot and
process-record provider call; a complete 128-link walk and exact re-observation
uses at most 258 record-provider calls and 516 boot-provider calls, without a
kernel-syscall count claim. Init remains a distinct root-owned anchor, caller UID
uses real UID, and root-owned ancestors are permitted. The explicitly selected
`MacOsArm64Sdk26_5` decoder is a pure 648-byte observational decoder for the
separately checked SDK 26.5 layout, observed on macOS 26.6.2 (25G83), 26.7.3 (25G342) and
27.2.1 (26B131) arm64. Production reads every ancestry link, init included, from
`kern.proc.pid` through hf-sys `read_into` and decodes it. The read requires arm64 and
an exact 648-byte record, and runs only after a structural self-witness: this process's own
record must equal `getpid`, `getppid` (read before and after), `geteuid`, status running and
libproc's start time for this process, and init's record must show parent 0, uid 0 and status
running. The result is cached per `(kern.osrelease, kern.osversion)` pair and is repeated when
the pair changes. A failed witness refuses that observation and is retried on the next read;
no target record is read after it (a self or init target was already read as witness evidence).
No OS build list exists (owner decision 2026-12-11, option B, reversing the exact allowlist
of 2026-11-18; see the
[E2-C S1 structural-host receipt](migration-receipts/E2-C-S1-structural-host.md)).
There is no libproc fallback: libproc refuses root-owned non-init processes for an
unprivileged caller, which would refuse Terminal and SSH sessions, and it only witnesses this
process's own start time. Chain identities are
compared elsewhere with libproc-derived identities, so the kernel record must equal
libproc on pid, parent, effective uid and start time wherever libproc can read the
process; tests sample that invariant. `writer_link`, `owner_entry` and recovery keep
libproc for their own reads. See the [E2-C S1 receipt](migration-receipts/E2-C-S1-init-reader.md). No socket generation correlation, cancellation authority, runtime
admission or external reader adoption follows from this seam.

The macOS arm64 task-control source path composes `cancel TASK [--json]` through
caller admission, existing-root read-only resolution and an independent durable
request commit. The original owner retains sole signal/wait custody; public
acknowledgement reports a request rather than process termination. A separate
`task-cancel-intent.v1` capability identifies this surface. `resume TASK [TEXT]
[--json]` performs caller, task, text and raw process-liveness checks, then refuses
without opening a write-capable Store or spawning. Both paths create no missing
root. These source paths do not establish new live qualification evidence.

Read-time owner supervision joins each task's complete lifecycle binding to its
bounded recorded owner inside the read-only snapshot. The shared command observer
supplies nonterminal capture/input overlays to status, list, page and event-log
reads; invalid owner evidence stays undecidable without hiding the task. Terminal
facts and persisted revisions are unchanged. An unobserved task whose child is dead
remains active/running while its bound owner is verified alive. The owner observes
completion and directs the original writer to publish the outcome. The child identity
remains dead. Missing or undecidable owner evidence adds no activity. Settled tasks
do not probe either identity. This read-only snapshot can still report unknown if the
owner has exited before its probe. There is no retry or inferred terminal outcome. Event response tokens include the
derived log state, while event cursor validity does not. Process observations use
the existing platform adapter under a soft command deadline.

At a healthy empty-prefix owner-channel EOF, the original writer performs no
further mutation and consumes its Store/raw/prepared/channel resources before
dropping an independent root hold. It reports `owner_lost` best effort and returns
zero without publishing terminal status, release or process-death evidence.
Partial frames, buffered parent mismatches, acknowledgement failures, poison and
unknown commits retain custody with classified causes. This shutdown guarantee
applies only to the observable healthy boundary, not every owner-death race.

The production [background requirement](background-requirement.md) declaration
uses HFTI v4 and an exact-payload HFTW v2 handoff. The canonical production
validator decodes historical v2 and declared v4 records individually; private
v3 fixture admission remains explicit. Required declarations preserve the
existing untracked execution path, while incidental declarations bind the fixed
600,000-millisecond policy before T0.

The macOS arm64 task runtime can launch Codex 0.179.0 through the internal
host entry. Its owner uses the recorded launch declaration and its writer
publishes the first valid session ID with capture before applying the Codex
settlement policy. Public `run` still refuses Codex and `backends` remains
Claude-only. See the [P23k receipt](migration-receipts/P23k.md).

The private [workflow run document](workflow-runs.md) qualifies ordered JSON
in hf-domain, renders typed refusals in hf-interfaces and composes the bounded
persisted envelope and read-back proof in hf-host. It opens no command, table
or capability.
