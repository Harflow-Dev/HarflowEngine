# Python tests gated off Linux until W02

The Python suite runs on hosted Linux and macOS runners. Tests that need the macOS
engine layer carry a marker from `tests/platform_scope.py`, a
`unittest.skipUnless(sys.platform == "darwin", ...)`. A marker is removed once its
behaviour exists on Linux. Reproduce the list with `grep -rn "@macos_" tests`.

## `macos_store_reads` (3)

These `test_ctl_empty_root` tests also run the store reads `list`, `status`, `cancel`
or `resume`, which need the macOS lease and platform layer until the Linux store-read
slice (L2) lands: `test_an_own_lock_that_is_not_a_regular_file_is_an_invalid_marker`,
`test_every_operation_answers_alike_on_a_missing_empty_and_own_lock_root_and_creates_nothing`
and `test_the_other_engines_lock_names_and_layout_are_not_empty`.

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
`test_fresh_store_has_no_task_catalog_coverage_authority`, which keeps `macos_store_reads`;
the inspect, recover and replay assertions run on Linux. The tests that pinned the
Linux-without-recovery behaviour changed: `state-recover` is a command on Linux and Linux
advertises `["ctl.v1", "version-info.v1", "state-recovery.v1"]`. The competing-process lock
test holds `fcntl.flock` on Linux (the production protocol; `lockf` does not conflict with it
there) and keeps `lockf` on macOS. The fixture seed tool's `initialize_empty` runs on Linux
(it needs only the lease and the store), so `seed_support` and `reads_support` stay
unchanged: the tool's `add_task` identity read still needs macOS arm64.

## D16 tests

The D16 tests that failed on Linux were test defects (hard-coded UID 503, `/private/tmp`,
an unmocked ACL check), fixed with `tests/d16_owner.py`, `tempfile` defaults and the
`acl_check` seam, so none is gated.
