# Launch budgets under load

Implemented locally on 2026-12-13. No commit, push, release, signing, live run or provider call occurred.

## Problem

Under CPU saturation `harflow-ctl run` ended with exit 3 ("Launch outcome is unknown") and left owner
processes running. The owner and the writer each started a fresh 5 s window for every startup step, so
a loaded host exhausted one of them while the ctl still had time left. The owner then entered
`retain_uncertain`, which is why owners stayed.

## What changed

- Owner: one shared startup deadline, 30 s from the owner's start (`io::STARTUP`, the handshake window of
  the Python supervisor), is carried in `Runtime::startup` and used by every step through the Started
  send: entry, environment receive (still also bounded by its own 15 s overall deadline), writer spawn
  and attach, ready wait, intent send and acknowledgement, backend preparation, agent spawn, the Spawn
  exchange, initial input and Started.
- Writer: one shared startup deadline, 30 s from the writer's start, covers entry, claim, intent receive,
  raw capture preparation, the initial acknowledgement, Spawn publication and raw view, and the Spawn
  acknowledgement send; on the refusal path also the NotStarted commit and reply. It is dropped once
  the Spawn acknowledgement or the NotStarted reply is sent.
- NotStarted branch: the owner's command send, acknowledgement receive, writer settlement wait and ctl
  reply use the owner's startup deadline. The settlement wait is bounded through a deadline-taking
  variant of `settle_writer` on this branch only; the final settlement in `drive()` stays unbounded.
  On expiry the definite NotStarted reply becomes retention plus exit 3 at the ctl.
- ctl: before T0 nothing changes (15 s budget, `LAUNCH_RESERVE` cutoff, `state_busy`). After T0 the whole
  `dispatch_child::launch` call has its own deadline of 35 s (`LAUNCH_WAIT`), with a `#[cfg(test)]` seam
  (`seams::launch_budget`). Worst case before exit 3 is about 15 s + 35 s. HarflowMac's start timeout is
  75 s and needs no change.
- Steady state is unchanged: every non-startup `io::deadline()` use keeps 5 s.
- The wire formats are unchanged; the deadlines are process-local.
- Harness: `tests/ctl_support.py` `TIMEOUT` is 75 s, the default for every ctl command the harness runs
  (it matches the Mac client's start timeout so a slow but correct `run` is not reported as `TimeoutExpired`).
- Docs: `docs/task-runtime-core.md`, `docs/decisions/empty-root-parity.md`, the comments in
  `dispatch_failure.rs` and `store_options.rs`.
- Parity ledger: P-LAUNCH-1 (Python SIGTERM and reap versus Rust retention).

## Tests

- 30 startup cases (`tests/startup_*.rs`) run as fresh-process cases through the cancellation owner runner
  (`CASES` in `tests/fresh_cases.rs`), because every task root leases a lock file for the life of its
  process and the process-wide lease table is capped. They cover per-stage delays that add up past one 5 s
  window, expiry at every stage, the NotStarted branch, cancel and resume by startup phase, and the post-T0
  ctl wait. One case covers a writer whose startup window has already expired when its raw capture
  preparation begins (`raw_prepare_delay` seam, which sleeps before the preparation); expiry in the middle of
  the preparation is not injected.
- BLOCKED: a delayed-ready test through the real `WriterLink` attach. `WriterLink::attach` spawns
  `invitation.ctl.physical_path __task-writer` and pins the child's observed executable against the
  invitation's ctl digest, so the child must be a real binary that speaks the writer bootstrap protocol.
  Only the release `harflow-ctl` does, and it has no `#[cfg(test)]` delay seams; the lib test binary does not
  handle `__task-writer`. The owner-side ready wait is tested through `WriterSlot::Thread`; the real link is
  covered only by the E2E and load runs (`tests/test_ctl_concurrent_run.py`).
- Steady-state `exchange()` keeps a fresh `io::deadline()` for the send and for the acknowledgement receive;
  only `exchange_by` (startup) shares one window. No unit test pins this: a send onto the pipe completes
  immediately, so a seam cannot make the send consume part of a window without also changing production
  behaviour. It is pinned by code structure (`exchange_within`) and review.

## S3/S4 note

No qualified receipt pins these values. The owner and writer startup budgets and the ctl post-T0 wait
changed, and the ctl binary digest changed, so E2 S3/S4 re-qualification is needed before acceptance.
Nothing was run here.

## Residual cases

- A launch the owner completes after the ctl gave up (after `T0 + 35 s`): the ctl reported exit 3
  truthfully; the owner may still commit T2 and publish a running task, then its Started send fails
  and it enters `retain_uncertain` (tests/ack_loss.rs).
- Owners left by `retain_uncertain` are unchanged by design.
- Under extreme delay the NotStarted reply can become retention plus exit 3 instead of a definite reply.
- Python signals and reaps on handshake timeout; Rust retains (P-LAUNCH-1).
- Fixed 2 s sub-windows remain inside startup steps: every spawn is capped at `min(deadline, now + 2 s)`
  (`hf-platform` `process/owned.rs:87`) and the `ps` helper is capped at 2 s (`process/table.rs:27`). They are
  small next to the 30 s window but are not extended by it.
- The writer's startup waits do not expire on their own when the owner is gone; the owner's startup
  deadline bounds them. This predates the change and is a follow-up.

## Follow-ups

- Fail fast before retention, and exit after a proven pre-spawn failure; both touch owner-loss and
  retention guarantees.
- E2 S3/S4 re-qualification with the owner's grant.
