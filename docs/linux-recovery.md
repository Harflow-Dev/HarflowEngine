# State recovery on Linux

`harflow-ctl state-recover` is served on Linux with the same flow, tokens, journals and
refusals as on macOS arm64. It has its own gate (`CtlServices::recovery_supported`), so
it does not enable the store-backed reads: Linux advertises `state-recovery.v1` and
nothing else beyond `ctl.v1` and `version-info.v1`.

## What carries over unchanged

- The flow is platform-free above its ports. Stale, mismatched and replayed tokens, the
  journal phases, completed-result replay and the `MaintenanceSession` exclusion behave as
  on macOS; the same Rust tests run on both platforms.
- Exclusion is `flock` on the lock files, the production lease on both platforms, and it
  conflicts with a Python `fcntl.flock` holder. (`fcntl.lockf` is a different, non-conflicting
  lock on Linux; the competing-process test uses `flock` there.)
- Archiving is descriptor-relative with no-follow opens. A name is moved with an atomic
  no-overwrite rename (`renameat2` with `RENAME_NOREPLACE` on Linux, `RENAME_EXCL` on macOS),
  never check-then-rename.
- A device number is recorded as `st_dev as i64` (a Linux `dev_t` is a `u64`), in the
  confirmation token, the journal and the maintenance session identity; every bit is kept,
  so a device above `i32::MAX` binds the same value in `state-inspect` and `state-recover`.

## Where Linux is stricter

- A filesystem without `RENAME_NOREPLACE` (the rename returns `EINVAL` or `ENOSYS`) refuses
  with an infrastructure failure. Nothing is renamed; the journal, source and backup stay as
  they were and a retry repeats the refusal until the filesystem is supported.
- Directory durability fails closed on Linux. A directory `fsync` that returns `EINVAL`
  or `ENOTSUP`/`EOPNOTSUPP` refuses where the reference engine's strict `os.fsync` of a
  directory would raise; `EIO`, `EROFS` and `ENOSPC` refuse on both platforms. macOS keeps
  tolerating `EINVAL` from a directory flush. Persistence on hosted CI (tmpfs, overlayfs) is
  not verifiable here.

`sync_dir` callers, mapped to their reference counterparts (stream A's parity condition: Rust
must not fail where the reference succeeds):

| Rust caller | Reference counterpart | Linux on `EINVAL`/`ENOTSUP` |
| --- | --- | --- |
| `archive_fs::descriptor::sync` (journal, backup, move barriers) | `state_recovery._sync`, strict `os.fsync` | refuses |
| `MaintenanceSession::acquire` (`maintenance.rs`, after the locks are held) | `state_recovery._raw_exclusive`, `_sync(root)`, strict | refuses (`sync_dir_strict`) |
| `MaintenanceSession::discard_created_locks` (`maintenance.rs`) | none (a Rust-only cleanup; its result is ignored by the caller) | tolerated (EINVAL only; ENOTSUP already refuses), unchanged |
| `small_file::replace` with `Flushed` (store fence, `store.recovery` record) | none (Rust-only store files) | tolerated (EINVAL only; ENOTSUP already refuses), unchanged |
| `initialize.rs` after the watermark and after the WAL marker (staged store) | none (Rust-only store) | tolerated (EINVAL only; ENOTSUP already refuses), unchanged |

The reference engine's `control._fsync_dir` is best-effort and swallows every `OSError`; no
Rust caller maps to it, so no caller is stricter than it.

## Store-backed reads on Linux (slice L2)

`harflow-ctl` serves the store-backed reads on Linux (`list`, `status`, `status-batch`,
`task-list-page`, `task-events`, `task-prompt`, `recovery-activity`, `interaction-events`,
`statistics-page`, `task-list-watch`, `task-pending-page`, `task-pending-status` and the
workflow reads) behind the same classification, lease and caller rules as macOS. The reads
are gated apart from `state-recover` (`CtlServices::recovery_supported`) and from the task
control paths (`CtlServices::control_supported`). `run`, `resume`, `register-artifact` and
`task-artifacts` and the capabilities `task-artifacts.v1`, `task-cancel-intent.v1` and
`run-background-requirement.v1` stay macOS arm64 only until slices L3, L6 and L10; a Linux
handshake lists 11 capabilities. `workflow-save` and `workflow-delete` parse and refuse as
"unavailable on this platform" on Linux. `--observer-parent` uses the `/proc` parent identity,
whose start time is the opaque boot-relative value of P-W02-1, not wall time. The `/proc`
process view skips entries refused for permission (see process primitives), so a
`hidepid=1` mount no longer refuses every managed read. This holds only when every ancestor
of the caller belongs to the caller's user; an ancestor owned by another user (an `sshd`, `sudo` or
root-supervisor parent) is still unreadable, has no row, and still refuses.
