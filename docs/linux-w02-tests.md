# Python tests gated off Linux until W02

The Python suite runs on hosted Linux and macOS runners. Tests that need the macOS
engine layer carry a marker from `tests/platform_scope.py`, a
`unittest.skipUnless(sys.platform == "darwin", ...)`. A marker is removed once its
behaviour exists on Linux. Reproduce the list with `grep -rn "@macos_\|@needs_task_control" tests`.

## `needs_task_control`

Tests that run `run`, `resume`, `cancel`, `register-artifact`, `task-artifacts` or the
`workflow-save` and `workflow-delete` commands keep a marker until the Linux slices L3
(artifacts), L6 (workflow save and delete) and L10 (run, resume, cancel). The marker is
`needs_task_control` (`CONTROL`: macOS arm64). It covers `ArtifactCase` and every class built on
it (15 classes in 8 files), `AncestryTests` and `ArtifactGateTests`, two `UsageTests` methods
(`test_artifact_limits_are_artifact_errors_not_usage_errors`,
`test_artifacts_do_not_require_json`) and `FixtureBytesTests.test_artifacts`. Tests that
mix the commands filter them instead: `test_ctl_empty_root` drops `task-artifacts`, `cancel`
and `resume` from its operation list, `test_ctl_history_no_side_effects` drops
`task-artifacts` from its read families, and `test_ctl_usage_and_root` lists `run`, `resume`,
`register-artifact` and `task-artifacts` among the invalid choices on Linux. The macOS-only
`run` tests (`RunOnAnExistingRootTests`, `ConcurrentRunTests`) keep their own gate.

## `macos_sandbox` (1 class)

`SandboxCase` in `test_ctl_sandbox_file_access` confines the engine with `sandbox-exec`.

## Un-gated by the Linux store-read slice (L2)

`STORE_READS` and `SUPPORTED` in `tests/platform_scope.py` and `tests/seed_support.py` are
macOS arm64 or Linux, so the black-box read tests (`ReadsCase`, `SeedCase`) run on Linux.
The `macos_store_reads` marker is gone: the three `test_ctl_empty_root` tests and
`test_fresh_store_has_no_task_catalog_coverage_authority` run on Linux. On Linux the
seed tool records process identities with `LinuxIdentity`, and
`test_fixture_seed_state.real_identity` derives the expected value from
`/proc/<pid>/stat` field 22 (read after the last `)`) and `boot_id`. The `--observer-parent`
test compares the start time with `ps` only on macOS (P-W02-1: the Linux value is opaque).
Linux advertises the 11 capabilities listed in `test_ctl_version_info`.

## Rust tests

The store-read test binaries in `crates/hf-host/tests` (`ctl_real_store`, `ctl_reads_store`,
`ctl_reads_bounds`, `ctl_history_store`, `ctl_feeds_store`, `ctl_pending_store`,
`ctl_pending_store_cursor`, `ctl_pending_store_gate`, `ctl_statistics_deadline`,
`ctl_statistics_index`, `ctl_chain_root_store`, `ctl_fence_store`, `ctl_watch_host`,
`task_watch_process`, `task_watch_roundtrip`, `read_session_production`,
`ctl_workflow_bounds`: 17 files) and `ctl_workflow_reads` (new) are gated on macOS arm64 or
Linux. In `ctl_history_store` the `task-artifacts` assertion and in `ctl_skeleton` the
`task-artifacts` usage case stay macOS arm64 (L3). In `ctl_workflow_bounds` the catalog-bound
tests that save and delete live in the `write_bounds` module (macOS arm64, L6); the read-bound
tests seed the catalog through the store rows and run on Linux. The workflow tests that
save or delete through the public commands stay macOS-only whole-file (L6):
`ctl_workflow_forms`, `ctl_workflow_authority`, `ctl_workflow_concurrency`,
`ctl_workflow_oracle`. `register-artifact` and `run_real_*` files stay macOS (L3, L10).
`hf-fixture-seed` has a `LinuxIdentity` arm and its six `seed_*` test files run on Linux;
its `sqlite3` oracle is the `sqlite3` CLI found on `PATH` off macOS, so the seed tests need it installed. `process/linux/tests_table.rs` covers the
permission-denied scan rule (the denial cases are skipped when the tests run as a superuser,
which can read every file).

## Un-gated by the Linux inventory slice (L4a)

The Linux `state-inspect` now walks the root with the descriptor inventory and observer,
so `recovery_supported` and the `recovery` proposal match macOS. The 36 tests that
carried `macos_platform_layer` (24, outside the three above) and `macos_recovery_proposal`
(12) run on Linux. `state-recover` is not a Linux command until L4b, so its tests keep
their own platform gates.

## Un-gated by the Linux recovery slice (L4b)

`state-recover` is served on Linux, so the second gate of `test_ctl_state_recover` and
`test_ctl_empty_root_recovery` is `RECOVERY_SUPPORTED` in `tests/platform_scope.py` (macOS
arm64 or Linux) instead of macOS arm64. The `list` assertion that followed the recovery in
`test_archives_bytes_and_returns_contract_shape_then_fresh_store` moved to
`test_fresh_store_has_no_task_catalog_coverage_authority` (gated until L2);
the inspect, recover and replay assertions run on Linux. The tests that pinned the
Linux-without-recovery behaviour changed: `state-recover` is a command on Linux and Linux
advertises `["ctl.v1", "version-info.v1", "state-recovery.v1"]`. The competing-process lock
test holds `fcntl.flock` on Linux (the production protocol; `lockf` does not conflict with it
there) and keeps `lockf` on macOS. The fixture seed tool's `initialize_empty` runs on Linux
(it needs only the lease and the store), so `seed_support` and `reads_support` stay
unchanged until L2: the tool's `add_task` identity read needed macOS arm64.

## D16 tests

The D16 tests that failed on Linux were test defects (hard-coded UID 503, `/private/tmp`,
an unmocked ACL check), fixed with `tests/d16_owner.py`, `tempfile` defaults and the
`acl_check` seam, so none is gated.

## Claude prompt transport policy (L9)

The platform-independent backend and declaration/invitation/metadata tests can
inject the Linux policy while retaining the macOS fixture bytes. The pure
`hf_host::prompt_policy::selected` selector builds outside the gated task runtime
on Linux. macOS host tests can inject Linux transport through dispatcher admission
and the owner runtime's trusted policy constructor. See the
[L9 receipt](migration-receipts/W02-L9-prompt-transport.md) for encoding and the
runtime evidence boundary. Linux public launch remains gated pending L10's actual
fake-child argv, stdin-byte and EOF checks.
