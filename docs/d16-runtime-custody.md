# D16 runtime fault-test process custody

This design governs the disposable-volume runtime ENOSPC harness on macOS arm64.
It is a test composition over an exact ordinary release `harflow-ctl`, not a new
engine control route, cancellation policy, process-containment claim or acceptance
receipt. Low-space admission is a separate completed tranche. Runtime exhaustion
must not start until the registration and healthy-custody checks below pass.

## Ownership and selected approach

The external guardian owns and waits for the ctl processes it launches. It does
not acquire the detached owner's original wait authority. The topology is:

```text
driver -> guardian -> short-lived ctl -> detached owner
                                          |-- writer
                                          |-- fake agent
                                          `-- transient discovery helper
```

The owner enters a new session. Writer and agent inherit its process group;
the original owner remains their waiter. See
[dispatcher handoff](../crates/hf-host/src/task_runtime/dispatch_child.rs),
[owner entry](../crates/hf-host/src/task_runtime/owner_entry.rs),
[writer launch](../crates/hf-host/src/task_runtime/writer_slot.rs), and
[agent launch](../crates/hf-host/src/task_runtime/owner_spawn.rs).

The guardian keeps an immutable registry of exact process instances. It uses
cooperative fake-agent abort first and, if needed, individual identity-checked
TERM/KILL of the registered scratch writer and owner. It never sends a group
signal, adopts a replacement PID, calls waitpid on a grandchild, or calls product
recovery/release to obtain cleanup permission. A shared process group helps check
provenance; it is not sufficient signal authority.

External re-observation followed by a PID signal is not atomic. The process can
exit and its PID can be reused between those operations. This design narrows that
window; it does not provide a kernel process handle or race-free signalling.
The cleanup grant is limited to this disposable finite-fake case and does not
extend to real providers or arbitrary descendants. A requirement for race-free
termination would need a separately qualified isolation boundary, such as a VM;
this composition must not claim to satisfy it.

## Guardian and observer packaging

The driver starts a guardian in a separate session before launching any ctl,
using private close-on-exec control pipes. The guardian owns
the case directory, mount registry, command subprocess handles, agent control
socket and lifetime timer. Driver disconnect/EOF or its lease expiry selects
cleanup, never another launch. The driver retains the guardian's actual child
handle until the final receipt; it must not return success while cleanup is live.
Guardian failure leaves an incomplete receipt and preserved resources for explicit
inspection. There is no claim that an OS stall or guardian crash always cleans up.

Use the existing [MacIdentity adapter](../crates/hf-platform/src/process/identity.rs)
for PID/start-seconds/start-microseconds/boot UUID and its distinct matching,
mismatch, dead and unknown observations. Do not derive signal identity from
`ps lstart`, a stored PID, a self-reported socket payload or kill(pid, 0) alone.

Implement a source-pinned, test-only process helper as a platform integration-test
executable, using the existing public identity, survivor-sample and executable-path
adapters. It is a direct child of the guardian with a bounded private protocol.
It is not a shipped binary, Cargo workspace member, ctl mode, new platform API or
fault hook. Its test-harness framing must be distinguished from protocol records.
Any necessary adapter/dependency change is a separate reviewed implementation
change, not permission to bypass the architecture guard.

Before arming, the observer seals its own copy of the case registry and allowed
role/action set. A later request cannot supply a replacement identity, add a PID,
or expand actions. Only registered writer/owner roles admit external signals;
the fake is released through its independent control channel.

Run observation and eligible signalling in that helper so the final full-identity
check and signal are adjacent. Persist the intention before the check, record the
actual result afterward, and perform no logging or other subprocess call in the
check-to-signal interval. Record helper source/executable digest, OS/SDK/toolchain,
protocol version and exact release ctl/helper pins with every case.

## Registration barrier before filling

Start from a fresh private case root and allowlisted environment. All guardian
logs, control sockets, binaries and fake watchdog state remain outside faulted
volumes. Use the ordinary release launch and leave private bootstrap channels to
the engine. Bootstrap failure is unexercised runtime coverage; it does not permit
filling or skipping cleanup.

1. The finite fake reaches a guardian-owned socket gate after reading its initial
   input and emitting init. Bind its connection to the kernel peer PID/UID, then
   independently sample its complete process identity. A case nonce binds the
   exchange but is not a replacement for kernel evidence.
2. Sample the fake's parent as the owner. Require exact release executable path,
   current UID, exact owner-mode/root argv and the expected session/group. Resolve
   argv with a bounded observation; its text only selects candidates.
3. Identify the unique writer child of that same owner. Require exact release
   executable, exact writer-mode argv, UID and expected group. There must be one
   live writer, not an arbitrary same-name process elsewhere on the machine.
4. Bookend each ancestry/path/argv observation with full identity reads. Recheck
   owner and fake after collecting the writer. Refuse any changed, ambiguous,
   missing, unreadable or incomplete role. Never rebind a registry entry later.
5. Record the task ID, root generation, attempt, original identities, executable
   pins, physical root/mount identities and the allowed cleanup actions in the
   outside-volume manifest. Product status/binding evidence corroborates the
   launch; it does not grant signal or wait authority.
   Prefer public read-only evidence. If the attempt is not exposed there, use an
   explicitly test-only, schema-pinned read-only snapshot of this disposable store
   with query-only access; account separately for SQLite shared-memory rebuilding.
   Missing or incoherent corroboration blocks arming. Never forge bootstrap frames,
   alter persistence or treat this as a supported client API.
6. Prove the fake abort channel, watchdog and guardian disconnect handling in a
   separate healthy custody case. Arm a fault only when all three main roles are
   registered, the ctl launch reply is reconciled and the driver/guardian lease
   is live. A late or unknown reply is not retried.

This barrier must also handle launch failure before the fake registers. Observe
case-scoped owner candidates while launching and preserve any unresolved bootstrap
processes. No missing fake registration is evidence that nothing was spawned.

## Finite fake and transient helpers

The admission fake's `eofwait` is unsuitable: a poisoned owner can keep stdin open
indefinitely, and watching the owner's death does not help when it retains. The
runtime fake needs an independent control socket and monotonic watchdog started
before its first workload gate. Abort, control EOF or deadline must exit the fake
even during gate wait, blocked output or input wait. Workloads remain bounded,
offline and descendant-free; the version probe is a separate finite path.

Do not interpret fake watchdog exit, guardian cleanup or a closed gate as product
cancellation, settlement or successful output delivery. Record them separately.
Closing a gate must not accidentally continue the remaining scripted workload.

The main three roles are not a complete process inventory. Survivor discovery
launches a transient process-table helper; see
[discovery ownership](../crates/hf-platform/src/process/survivors.rs).
Observe expected helper activity separately. A helper pathname or group membership
does not add cleanup authority. Unexpected or unresolved helpers block fault
arming or final cleanup as appropriate; no broad kill fills the observation gap.
Do not rely on automatic fork tracking: Darwin's SDK marks NOTE_TRACK/NOTE_CHILD
unsupported. Sampled inventories remain observations, not complete containment.

## Observation and cleanup state machine

Use one absolute case lifetime of 300 seconds, with at most 30 seconds for role
registration, 90 seconds of fault observation, 10 seconds of cooperative abort,
and 30 seconds for external cleanup. Phase budgets do not renew the lifetime.
Each external subprocess also has its own bounded wait and output cap. Synchronous
kernel/filesystem calls can still outlive a soft deadline; preserve that uncertainty.
The initial implementation must test these bounds before mounting a fault volume.

States are `preparing`, `registered`, `fault_armed`, `observing`, `restoring`,
`draining`, `terminating`, `settled`, or `preserved`. A failure never transitions
back to launch or re-arms the fault. Keep measurement verdict and cleanup verdict
independent: clean teardown cannot repair missing ENOSPC evidence.

1. Close the measurement interval and record public replies, raw/index/watermark
   observations and any retained cause before intervention. A filler ENOSPC alone
   does not prove an engine syscall returned ENOSPC. Missing cause is possible
   because cause persistence itself is best effort on the faulted filesystem.
2. Restore capacity by removing only the registered filler/reserve, under fresh
   mount and inode checks. This is test cleanup, not permission to reopen poisoned
   handles, retry a mutation, release a slot or run state recovery.
3. Abort the fake through its independent channel; allow its original owner to
   reap it. Observe the registered fake exited or dead. A zombie is exited, not a
   candidate for another signal; record who still owns its reap obligation.
4. If normal engine exit does not finish, target the registered writer first.
   Immediately revalidate full identity, UID and bound executable provenance;
   unknown or mismatch forbids signalling that PID. TERM once, observe for up to
   two seconds, then KILL once only after another fresh matching check. The owner
   remains alive as its original waiter. No signal success establishes exit.
5. Only after writer exit and agent exit are observed may the same sequence target
   the original owner. Confirm no unresolved discovered helper remains before
   removing its original waiter. If bootstrap failure prevents this order, preserve
   the case instead of weakening the rule.
6. Wait only on the guardian's direct command/helper children. Record independent
   exit/death observations for other registered identities. A replacement identity
   means the original instance ended; it never becomes a cleanup target. Unknown
   observations preserve resources. An exited zombie grants no terminal, release
   or product settlement claim.
7. Before detach, require a bounded, complete observation of current case-associated
   candidates, no unexplained root/image holders, warning-free holder inspection
   and exact image/device/mount mappings. Inventory failure is unknown, not empty.
   Perform normal detach only; confirm unattached before deleting the original
   identity-checked backing file. Any undecidable process or holder preserves it.

Even clean process teardown cannot prove durable terminal publication or discharge
an uncertain product obligation. Those remain separate D16 assertions.

## Implementation stages and gates

1. Commit this reviewed design without launching a runtime fault.
2. Add the test-only observer, guardian and abortable finite fake. Dedicated tests
   cover identity mismatch/unknown, PID reuse, role ambiguity, changed boot,
   disconnects, timeouts, signal refusal/order, output bounds and preserve paths.
   Inherited descriptors must not keep the driver's disconnect pipe alive, and
   the guardian timer must remain effective independently of pipe EOF.
   Independently review and commit the completed custody foundation.
3. Run healthy custody and controlled supervisor-disconnect cases with no full
   filesystem. Observe all process identities, original waits versus observations,
   every intervention and no leftover process/holder. Commit any resulting fixes
   separately after post-fix verification. These are custody evidence, not ENOSPC.
4. Add and independently review runtime output/state exhaustion cases. Pin exact
   runtime and observer/helper artifacts, use bounded disposable images, measure
   actual faults and recovery separately, and commit each cohesive implementation
   stage. No exact T0/terminal failure claim follows from agent-gate timing alone.

All stages preserve unrelated working files and S4 seals. Commits are local;
pushes, releases, live-provider runs and aggregate acceptance are separate actions.

## No-image stdout control

The test-only `output-control` mode adds one healthy stdout interval with no
filesystem fault mechanism. Its immutable case mode selects distinct one-shot
nonce-bound output and result gates. The independent fake control thread aborts
on EOF, invalid sequence or watchdog expiry even while stdout blocks. A reply
reports completed pipe writes, separately from committed lifecycle publication.

Before output release and before result release, bounded no-follow raw snapshots
are reconciled with one query-only schema-9 transaction over the ordinary
writer's lifecycle and ownership rows, pinned to ownership metadata version 1.
Task, operation, attempt, generation and exact owner/fake instances match the
registered launch binding. SQLite type and byte-length guards bound observation
text before it crosses into the driver. Each checkpoint records observation time,
hashes, raw device/inode and lengths, lifecycle and ownership revisions, observed
ownership phase and lifecycle traits. The two revisions are independent: the
ownership revision may initially be ahead of lifecycle. Across checkpoints,
ownership revision and phase stay unchanged while lifecycle revision and stdout
offset advance. Both SpawnObserved (2) and AcceptanceRecorded (3) are admitted.
Cancellation is absent in both records. Neither checkpoint admits a committed
result, exit, drain, loss, gap or truncated event projection; input closure may
vary. The raw prefix retains the init and four controlled frame identities.
Stderr remains empty with unchanged identity. Database and raw files share the
private case root's device. Query-only SQLite may rebuild scratch SHM.

Lifecycle rows have neither per-stream EOF bits nor raw device/inode bindings.
The separate fixture capture tables are not the ordinary writer's observation
source. Raw identities are independent pathname/descriptor snapshots, stable
across checkpoints; they do not establish membership in the live writer's file
descriptors. The authenticated fake and distinct result gate establish the
controlled pre-result protocol. This is a no-image layout observation only.

Every new wait and pre-release check shares one 90-second phase bound inside the
300-second case budget. Driver EOF or unexpected extra input aborts the sequence.
Failure closes fake control and permits no later gate. Cleanup in this mode
requests no observer signal, preserving any matching or unknown survivor or
unresolved helper. A pass requires completed terminal status, settled fixture
custody and actual guardian exit. It does not qualify TERM/KILL, a mounted layout,
individual syncs, crash durability or errno attribution. The writer's append
validates its retained hold/root, both raw files and loss record, writes and syncs
stdout, performs the empty stderr append and full sync, then checks hold/root
again. The checkpoints do not distinguish these individual operations.

Any later attribution of ENOSPC to the stdout append requires bounded,
independent observation of errno 28 at the original immutable writer identity,
on the exact stdout descriptor bound to its path, device and inode, during the
stdout-only measurement window. Evidence must distinguish an actual write from
acquisition, sync, disappearance and unknown context. Filler ENOSPC, a raw gap, generic failed
status or a best-effort retained cause alone is insufficient. Privileged tracing
requires a separate owner decision; this healthy control grants no such access.

## Prepared mounted healthy stdout control

`tests/d16_runtime/mounted.py` is a separate explicit wrapper around the existing
`output-control` actor. Its static CLI is:

```sh
PYTHONPATH=tests /absolute/pinned/python3 -S -m d16_runtime.mounted --packet /absolute/packet.json
```

Static validation reads the exact packet, pins, source manifest and parent
filesystem identities and performs a bounded read-only parent ACL inspection.
It creates no files or case, and never starts an initializer, image or actor.
The execution path independently inspects the exact parent,
reserved case and mounted root with bounded `ls -lde`; prior home ACL evidence
is not substituted. The owner-facing run packet must include its separately
observed parent ACL evidence. Execution is selected only by adding
`--execute EXACT_PACKET_BYTE_SHA256`; this selector is an operator guard and
supplies no owner authorization. No image, mount or actor execution is authorized
by preparing the wrapper or passing its mock checks.

The packet pins one direct child case of an existing UID 503 home-directory
parent, owned by UID 503 and mode 0700. Exclusive `mkdir` consumes that case once;
contention, replay and failures preserve the reservation. Packet fields include
source and harness commits, complete runtime Python source hashes, real Python
3.13.5 path/hash, component paths/hashes/source commits, parent device/inode and
the fixed `healthy-no-fill-v1` policy. Parent identity must match. Copied ctl,
observer and initializer live in `case/pins`, outside the guardian's PATH;
`case/bin` contains only the pinned fake Claude executable. HOME, TMPDIR, repo,
state database, control socket, backing image and evidence stay on the host.
The complete manifested runtime Python package is also copied into the private
case and verified before the guardian imports it through its private PYTHONPATH.
The selected packet's exact bytes and SHA-256 selector are retained in the case.

The initializer receives exact bytes `{}` with no LF through its ordinary
`initialize_empty --root CASE/state` fixture operation. The wrapper checks the
schema-9 marker, application ID, WAL-aware query-only metadata and empty task,
launch, ownership and lifecycle catalogs, before creating the empty owned payload
mountpoint. This FsyncOnly fixture does not qualify product durability. The
retained initializer/release ctl/precreated payload pairing remains unexercised
until the separately approved mounted run; a refusal preserves the case.

The only image operation is a fixed 1 GiB APFS UDIF healthy volume. Host free
capacity must exceed image size plus 1 GiB headroom; initial and final image free
capacity must remain at least 512 MiB. Independent hdiutil mapping, diskutil APFS
UUID, backing identity and distinct payload device corroborate the image. The
payload inode/device is checked at both lifecycle checkpoints and immediately
before each gate send. DB and root identity checks remain separate. The inventory
allows only the exact generation/task/attempt raw and lock files; the named
`.fseventsd`, `.Spotlight-V100` and `.Trashes` OS directories are recorded without
descending into them. Unknown top-level metadata is a refusal. No filler,
sentinel, pressure allocation, signal or fault mechanism exists in this wrapper.

Every host child has a durable intent, PID and actual wait record. Commands have
fixed 8/10/30-second deadlines and a combined 1 MiB output cap. A missed deadline
retains the original handle through at most five seconds of additional bounded
observation. Even a successful late attach is fatal and permits no subsequent
effect or detach. Still-running commands receive a bounded directed Darwin `ps`
observation; missing metadata remains unknown. The wrapper reports unresolved
PIDs and explicitly ends handle custody when its process exits. Global hdiutil
inventory is represented only by its digest and case-relevant matching rows.

Normal detach requires actual guardian exit zero, matching successful receipt,
complete cooperative-only audit and gate sequence, matching registered boot,
unchanged identities, bounded final raw copies with audited prefix hashes and
empty stderr/loss, same-boot absence of recorded process PIDs and original owner
group candidates, and warning-free empty lsof scopes for state and the mounted
filesystem. These are observations visible to UID 503, not system-wide proof.
After a final independent mount attestation, detach is attempted once without
force; attachment absence and the original empty mountpoint identity are then
checked. Backing and evidence remain. No exception/finally branch detaches,
retries, deletes or signals. Any uncertainty requires read-only inspection and a
fresh owner decision before any later normal detach.

### Separate no-engine APFS restoration candidate

`python -m d16_runtime.apfs_restore --packet PACKET` is inert validation.
Only `--execute EXACT_PACKET_BYTE_SHA256` selects execution; selection is not
owner authorization. The v3 harness is an integrated no-engine candidate. Prior v1/v2
attempts remain preserved failures. Image creation, attach, allocation, restoration and
detach remain outside its offline review and require an exact separately
authorized run packet.

The closed `apfs-restoration-no-engine-v3` packet pins UID 503, Darwin arm64,
Python 3.13.5 stub and executable digests, source revision and complete harness
manifest, a private direct home child parent identity and a fresh `apfs-*` case.
The fixed backing is `CASE/restoration.dmg`; `CASE/mount-root/payload` contains
only OS metadata and the private `restoration-files/{reserve,filler}` namespace.
The packet, private harness, HOME/TMPDIR and journals remain outside mount-root.
This path reuses the healthy identity validators but has separate lifecycle
functions and raw capacity policy; healthy wrapper signatures and checks are
unchanged. No product initializer, ctl, observer, fake agent, runtime fault seam,
engine state or release writer participates.

A 2 GiB host admission check precedes the fixed 1 GiB APFS image. The one owned
worker writes a nonzero 32 MiB reserve in 1 MiB chunks, verifies flush, close,
single-link inode and non-sparse allocation, then writes a different exclusive
filler. A before-pressure sample at or below 8 MiB refuses before filler creation.
The filler starts with 1 MiB requests and switches once to 768 KiB when the
previous verified sample is above 8 MiB and at most 32 MiB; the switch remains
sticky after any rebound and is durably recorded before the first fine request.
Intent/result records include actual requested lengths and allocation summaries
include requested bytes. The v3 packet pins this closed schedule, the exact-filler-write-enospc
admission mode, and refuses v1/v2 or mixed policy fields.
There are at most 992 filler attempts; the reserve remains 32 requests of 1 MiB.
No size change or further write follows a short write or error. Combined requests
are capped at 1 GiB and 1,024 attempts without retry.
Host free space must remain at least 1 GiB; marginal host capacity intentionally
preserves the case. At most 8 MiB remains a stop-before-next-write guard; reaching it without
a qualifying write errno preserves. Pressure admission requires the final
Python os.write call to return literal ENOSPC (28) on the exclusive filler
descriptor after positive non-sparse writes. The interpreter may internally
retry interrupted syscalls; this does not claim one kernel invocation.
Each filler write binds the fixed pattern digest, requested length, ordinal,
held descriptor and no-follow entry with exact size and identity bookends.
The errno boundary must leave size and physical allocation unchanged.
Clean flush/close, unchanged identity and length, and independently verified
final non-sparse physical allocation are required. Intermediate successful writes
may have deferred physical accounting; fsync may settle that accounting. A separately
attested same-device post-close capacity sample must report fewer available
bytes than before pressure; no arbitrary drop threshold is added. Raw write/flush/close failures are
recorded separately from host evidence failures. A short write records its exact byte count and ends pressure without retry;
it preserves the case even if low capacity is observed. Only the exact filler write ENOSPC admits pressure. Reserve, flush, close,
host, journal, short-write, identity or unknown failures preserve.

Pressure ends before restoration. Exact guarded reserve unlink must recover at
least 16 MiB while the registered filler remains unchanged; filler unlink then
must recover at least 512 MiB. Each observation window is at most ten seconds
and samples at most once per second. Durable intents precede directory-relative
unlinks. Checks and unlink are separate operations: a same-UID race remains.
The private namespace has one authorized mutator, while OS metadata may change.
Capacity deltas are evidence only within those attribution limits. Both polls,
identity checks, native metadata commands and unlinks share the immutable
30-second restoration budget. It may expire before either ten-second poll
finishes, or before both polls can run; no local poll extends it. The exact
future run packet must disclose that timing margin and preserve on expiry.

The supervisor retains each original helper wait handle and sends one bounded
digest-bound start frame over an inherited pipe. Each helper has its own session,
fixed isolated Python bootstrap and verified private imports. EOF or unexpected
control bytes permanently stop new effects. Absolute setup/pressure/restoration/
settlement budgets are 240/90/30/220 seconds inside 600 seconds overall. A native
command is refused unless its unchanged timeout and five-second observation
window fit. A blocking syscall can outlive a deadline: the supervisor closes
control, records uncertainty, retains the original handle and never signals,
replaces the worker or detaches. Records are capped at 8 KiB, aggregate protocol
output at 256 KiB and each host journal at 2 MiB.

Only complete flushed evidence and actual original worker wait zero admit the
independent settlement helper. It checks same boot, absence of every prior PID
and the original numeric worker session and group, including PID reuse,
then requires warning-free empty `lsof -t +D CASE/mount-root` and
`lsof -t +f -- CASE/mount-root/payload`, each exit 1, without filtering PIDs.
Before image creation or attach, the volume worker must prove
`os.getsid(0) == os.getpid()` and `os.getpgrp() == os.getpid()` and a valid boot
UUID. Settlement uses the three-column PID/parent/group census and bounded
`os.getsid(pid)` observations under the original deadline. ESRCH is accepted
only for a vanished row with no prior PID, parent or group association; other
lookup errors or missing session evidence preserve the case. Controller
metadata helpers already waited before settlement are included among prior
PIDs; the current settlement helper and its parent are not added to that set.
Global census rows are digested and redacted. All volume descriptors are closed
before holder checks. One ordinary detach rechecks exact mapping, UUID, backing,
underlying directory and recovered capacity; an uncertain issued detach is
reported as unknown. The backing image and all host evidence remain. No retry,
force detach, recursive removal or automatic cleanup follows uncertainty. A
passing run would measure reported availability recovery in this disposable
layout after the witnessed filler allocation refusal. It would not prove
post-removal allocation success, availability at most 8 MiB, poisoned-process
exit, Rust writer ENOSPC attribution, durability or release qualification.
No post-restoration allocation probe is included.
