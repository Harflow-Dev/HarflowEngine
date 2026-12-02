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
