# E2-C S1: structural host check for the caller kernel reader

Date: 2026-12-11. Base `4029225`. Status: accepted; owner GUI-shell run passed with a qualifying D10b branch line.

Supersedes the build allowlist of [E2-C-S1-init-reader.md](E2-C-S1-init-reader.md) and
[E2-C-S1-host-25G342.md](E2-C-S1-host-25G342.md).

## Reason

The reader allowed only the exact `(kern.osrelease, kern.osversion)` pairs `(25.6.0, 25G83)` and `(25.6.0, 25G342)`.
After the host updated to macOS 27.2.1 (`26B131`, `kern.osrelease` 27.2.0), every caller observation refused, so owner
entry and writer admission could not start tasks. Owner decision 2026-12-11 (option B) replaces the allowlist with a
structural self-witness and reverses the option A decision of 2026-11-18.

## Change

- `caller/kernel_reader.rs`: `QUALIFIED` and `qualify()` are removed. Each read still requires arm64 and an exact
  648-byte record. Before any target record is decoded, the reader reads this process's own record and init's record and
  checks them against independent values:
  - own record: pid equals `getpid`; parent equals `getppid` (read before and after the record; pid, parent and euid
    must be identical across the two reads); uid equals `geteuid`; status is 2; start seconds and microseconds equal
    libproc `pidinfo::<BSDInfo>(getpid())`;
  - init record: pid 1, parent 0, uid 0, status 2.
- The witness result is cached in a `WitnessCache` keyed by the `(osrelease, osversion)` strings of the last complete
  witness. The production reader uses one static cache. A failed witness changes nothing. A poisoned lock refuses.
- Every failure is the existing unknown refusal. There is no fallback. libproc witnesses only this process's own start
  time and never reads another record.
- Residual risks: a layout change that moves fields for some processes but not for this process or init; a same-offset
  meaning change such as uid @420 becoming the real uid while euid equals ruid; a weak uid witness when the engine runs as
  root; status witnessed only by its expected value. `validate()` still bounds every value.

Files:

- Code: `caller/kernel_reader.rs` (witness, `WitnessCache`, trait additions, allowlist removed); doc comments only in
  `caller/record.rs` and `caller/system.rs`.
- Tests: `kernel_reader/fake.rs` (new, scripted platform), `kernel_reader/witness_tests.rs` (new), `kernel_reader/tests.rs`,
  `kernel_reader/os_tests.rs`, and `tests/caller_system_reader.rs` (allowlist branch removed).
- Docs: `docs/architecture.md`, `docs/process-primitives.md`, forward links in `E2-C-S1-init-reader.md` and
  `E2-C-S1-host-25G342.md`, and this receipt.

## Evidence: 26B131 probe (2026-12-11)

Probe `kp_probe27.py`: it spawns one `ps -axo pid,ppid,uid,ruid,lstart`, then reads ctypes
`sysctl(CTL_KERN, KERN_PROC, KERN_PROC_PID, pid)` for each pid. No engine or product process was run.

- Results on 26B131 arm64: 1050 pids. 1049 returned 648 bytes. One returned 0 bytes: a process that exited between `ps`
  and the read. The probe did not count failed sysctl calls.
- For all 1049, the following equal `ps`: pid @40, parent @560, effective uid @420, and start seconds @0 (to the
  second, via `lstart`).
- Range-checked only: start microseconds @8 (0..1e6; `ps` has no microseconds, the OS tests compare them with libproc)
  and status @36 (1..=4; an extra read showed status 2 (SRUN) for the probe itself, its parent and init).
- Earlier evidence: 25G83 (`E2-C-S1-init-reader.md`, owner run 2026-11-19) and 25G342 (`E2-C-S1-host-25G342.md`).

## Agent-shell run

Host: `uname -m` arm64; `kern.osrelease` 27.2.0; `kern.osversion` 26B131; `sw_vers` ProductName macOS, ProductVersion
27.2.1, BuildVersion 26B131. Base `4029225` plus the working tree of this change, run on 2026-12-11.

- `cargo test -p hf-platform --locked --lib kernel_reader -- --nocapture`: 24 passed, 0 failed, 1 ignored. The OS test
  `kernel_reader_reads_root_owned_non_init_process` asserted the witness on this host, then read 20 root-owned
  daemons (parent 1, stable across two reads, libproc refused each).
- `cargo test -p hf-platform --test caller_system_reader -- --nocapture`: 5 passed, 0 failed. No "unqualified host" line.
  D10b output: `D10b: no root-ancestor chain available (3 candidates gone or zombie, 0 skipped on read errors or walk
  bound)`. No `D10b branch` line was printed, so this run is not qualification of the root-owned-ancestor path.
- `cargo test -p hf-platform --locked` (all targets): 294 passed, 0 failed, 13 ignored.
- `cargo test -p hf-host --locked task_runtime`: 107 passed, 0 failed, 66 ignored (summed over all targets).
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `python3 scripts/check-architecture.py`, `python3 scripts/check-legacy-names.py` and
  `python3 -m unittest discover -s tests -p 'test_architecture*.py'` (33 tests) passed.

## Manual smoke (2026-12-11)

Debug `harflow-ctl` builds, run from the agent shell under `env -i` with fresh scratch `HOME`, `HARFLOW_STATE_ROOT`
and `TMPDIR`, and a fake `claude` (the repository's `fake_claude.py`) on a closed `PATH`:
`harflow-ctl run --backend claude --freedom unrestricted --repo <scratch> --prompt "Run the scripted task." --json`.

- Base `4029225` (binary sha256 `df260686…`): exit 1, `invalid_params` "Standalone launch admission refused or
  incomplete."; the state root stayed empty.
- This change (binary sha256 `106c8827…`): exit 0 with a task id; `status` later reported `completed`, exit code 0.

The refusal message is generic; it is attributed to the allowlist by the before/after contrast on the same host and
procedure. The caller chain was the agent shell, not Terminal.app.

## Owner run (GUI shell)

Procedure: from an owner GUI terminal run `cargo test -p hf-platform --test caller_system_reader -- --nocapture`, and
record beside the output the date, account, build, `uname -m` and `sysctl -n kern.osrelease kern.osversion` (expected
arm64, 27.2.0, 26B131), the printed `D10b branch` line and the pass count. Acceptance requires 5 passed and a printed
`D10b branch` line: `own ancestry has a root-owned non-init link` or `same-uid process under a root-owned non-init
ancestor`. A pass that printed only `D10b: no root-ancestor chain available` or `search budget exhausted` is not
qualification. A refusal or mismatch stops the commit.

Result: 2026-12-11 19:54 WIB, account `nayandahabertypersonal`, iTerm.app, macOS 27.2.1 (26B131), base `4029225` with
the uncommitted change (`git diff` sha256 prefix `0ee7c528be76d0b5`, unchanged at record time), run with `--locked`.
`uname -m` arm64; `kern.osrelease` 27.2.0, `kern.osversion` 26B131. Printed
`D10b branch: own ancestry has a root-owned non-init link`. Result: 5 passed, 0 failed; exit 0. Accepted.
