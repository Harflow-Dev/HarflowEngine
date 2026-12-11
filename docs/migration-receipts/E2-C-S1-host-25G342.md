# E2-C S1: qualify macOS build 25G342

Superseded: the build allowlist described here was replaced by a structural self-witness on
2026-12-11. See [E2-C-S1-structural-host.md](E2-C-S1-structural-host.md).

Date: 2026-12-10. Base `1c03431`. Status: agent-shell run green; owner Terminal.app run passed (2026-12-10).

Repeats the qualification of [E2-C-S1-init-reader.md](E2-C-S1-init-reader.md), including its 2026-11-19 owner run
(build `492f24f`, Terminal.app), for a second build.

## Reason

The host updated automatically to macOS 26.7.3 (build 25G342) on 2026-12-09. `kern.osrelease` is unchanged (25.6.0), but
`kern.osversion` changed from 25G83, so the caller kernel reader refused every observation: its allowlist is checked on
every read and lists reviewed `(kern.osrelease, kern.osversion)` pairs only. Owner decision 2026-12-10: qualify 25G342.

## Change

- `caller/kernel_reader.rs`: `QUALIFIED` becomes `[("25.6.0", "25G83"), ("25.6.0", "25G342")]`. No other code change;
  25G83 stays qualified.
- `tests/caller_system_reader.rs`: the OS-test qualification constant mirrors the production array and
  `qualified_or_refused` checks membership, so the positive branch runs on this host.
- Unit tests in `kernel_reader/tests.rs` cover the new pair and near-miss refusals.
- Docs: `docs/architecture.md` and the `record.rs` doc comment name macOS 26.6.2 (25G83) and 26.7.3 (25G342).

## Layout evidence (read-only)

A ctypes `sysctl` read of `kern.proc.pid` for every existing process on 25G342, with no process spawned: 847 records,
all 648 bytes. Pid, parent, uid and start seconds equal `ps` for every record. Start microseconds are covered by the OS
tests' libproc comparison; status is covered only by decoder validation.

## Agent-shell run

Host: `uname -m` arm64; `kern.osrelease` 25.6.0; `kern.osversion` 25G342; `sw_vers -productVersion` 26.7.3.

- `cargo test -p hf-platform --lib kernel_reader -- --nocapture`: 12 passed, 0 failed, 1 ignored. The OS test
  `kernel_reader_reads_root_owned_non_init_process` read 20 root-owned daemons (parent 1, stable across two reads,
  libproc refused each).
- `cargo test -p hf-platform --test caller_system_reader -- --nocapture`: 5 passed, 0 failed. No "unqualified host"
  line was printed in either run. D10b branch: `D10b: no root-ancestor chain available (3 candidates gone or zombie, 0
  skipped on read errors or walk bound)`, as expected for an ancestry without `login`.
- `cargo test -p hf-platform` (all targets): 31 test binaries, 155 passed, 0 failed, 10 ignored.
- `cargo fmt --check`, `cargo clippy -p hf-platform --all-targets -- -D warnings`, `scripts/check-architecture.py`,
  `python3 -m unittest discover -s tests -p 'test_architecture*.py'` (33 tests) and `scripts/check-legacy-names.py`
  passed.

## Owner run (Terminal.app)

Passed. Procedure: repeat the 2026-11-19 run: from Terminal.app run `cargo test -p hf-platform --test caller_system_reader --
--nocapture`, and record beside the output `uname -m`, `sysctl -n kern.osrelease kern.osversion` (expected arm64, 25.6.0,
25G342), the printed `D10b branch` line and the pass count. Acceptance requires 5 passed and a printed `D10b branch`
line: `own ancestry has a root-owned non-init link` (the 2026-11-19 result) or `same-uid process under a root-owned
non-init ancestor`; both admit a chain through a root-owned non-init link read on this build. A pass that printed only
`D10b: no root-ancestor chain available` or `search budget exhausted` is not qualification. A refusal or mismatch stops
the commit.

- Date, account, build: 2026-12-10 06:22 local (2026-12-09 23:22 UTC), account `nayandahabertypersonal`, working tree of
  this change on `1c03431`.
- Host identity: arm64; `kern.osrelease` 25.6.0; `kern.osversion` 25G342.
- D10b branch: `D10b branch: own ancestry has a root-owned non-init link`.
- Result: 5 passed, 0 failed, including `observe_caller_admits_root_owned_ancestor_when_present` and
  `kernel_identities_match_libproc_for_ancestry_and_spawned_children`. No "unqualified host" line.
