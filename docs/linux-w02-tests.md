# Python tests gated off Linux until W02

The Python suite runs on hosted Linux and macOS runners. Tests that need the macOS
engine layer carry a marker from `tests/platform_scope.py`; each marker is a
`unittest.skipUnless(sys.platform == "darwin", ...)`. The W02 Linux port removes a marker
once its behaviour exists on Linux. Reproduce the list with
`grep -rn "@macos_" tests`.

## `macos_platform_layer` (27)

The Linux `harflow-ctl` exposes only `version-info`, `state-inspect`, `workflow-save`
and `workflow-delete`, and has no recovery filesystem (`recovery_fs`, `archive_fs` are
`cfg(target_os = "macos")`), so `state-inspect` reports `recovery_supported` false and
never true, and never returns a `recovery` proposal.

- `test_ctl_empty_root`: 3 tests (`test_an_own_lock_that_is_not_a_regular_file_is_an_invalid_marker`,
  `test_every_operation_answers_alike_on_a_missing_empty_and_own_lock_root_and_creates_nothing`,
  `test_the_other_engines_lock_names_and_layout_are_not_empty`).
- `test_ctl_state_inspect_proposals`: 4 tests.
- `test_ctl_state_inspect_proposals_token`: 13 tests.
- `test_ctl_state_inspect_proposals_walk`: 7 tests.

## `macos_recovery_proposal` (12)

These tests fail on Linux only at the `recovery_supported` is true assertion
(`tests/proposal_support.py`) or on the missing `recovery` key; their status, reason and
message already match. The cause is the missing recovery and archive layers; the verdict assertions are
already portable, so these tests run on Linux once the W02 port provides those layers.

- `test_ctl_fence` 1, `test_ctl_journal_hardening` 1, `test_ctl_recovery_record` 3,
  `test_ctl_state_inspect` 1, `test_ctl_wal` 4, `test_ctl_wal_acceptance` 1,
  `test_ctl_watermark` 1.

## D16 tests

The D16 tests that failed on Linux were test defects (hard-coded UID 503, `/private/tmp`,
an unmocked ACL check), fixed with `tests/d16_owner.py`, `tempfile` defaults and the
`acl_check` seam, so none is gated.
