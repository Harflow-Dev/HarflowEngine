# Development

Run from this repository, independently of sibling checkouts.

```sh
cargo fmt --check
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/check-architecture.py
python3 scripts/check-legacy-names.py
python3 -m unittest discover -s tests
cargo run --locked -p hf-host --bin harflow-engine-scaffold
```

## Shared checkout across macOS accounts

The workspace can be used from more than one macOS account. Home directories, toolchains and permissions are per account, and a `target/` directory created by another account must not be reused: `libsqlite3-sys`'s build script fails with `EPERM`, and the failed copy can truncate a file in that account's cache. Use a per-account target directory and `CARGO_HOME`, and limit build jobs so builds can run alongside other work:

```sh
export CARGO_TARGET_DIR="$WORK_DIR/target"
export CARGO_HOME="$WORK_DIR/cargo-home"
export CARGO_BUILD_JOBS=2
```

`WORK_DIR` is any writable directory outside the repository. On an account with its own Rust toolchain, nothing else is needed. Otherwise, without modifying the account that owns the toolchain, read its installation and work offline from a copy of its registry:

```sh
export RUSTUP_HOME="$TOOLCHAIN_ACCOUNT_HOME/.rustup"
export PATH="$TOOLCHAIN_ACCOUNT_HOME/.cargo/bin:$PATH"
export CARGO_NET_OFFLINE=true
mkdir -p "$CARGO_HOME"
cp -R "$TOOLCHAIN_ACCOUNT_HOME/.cargo/registry" "$CARGO_HOME/registry"
```

Yield during full strict Mac runs when a coordinator asks. Keep durable evidence out of `/private/tmp`.

CI runs static checks, build and tests on macOS and Linux. Windows runs only `cargo check` and clippy on library and binary targets (formatting is OS-independent and checked on the Unix runners; Windows tests and all-target clippy are unmeasured and deferred because the platform layer is Unix-only). Local checks do not establish hosted CI success. No publication or release workflow is installed.

## Lifecycle conformance

The suite runs the vendored HarflowMCP lifecycle conformance against the built `harflow-ctl` on macOS arm64; see [Lifecycle conformance](conformance.md).

## D16 test-only custody support

The source under `tests/d16_runtime/` and the ignored `hf-platform`
`d16_process_observer` integration test implement the private protocol described
in [D16 custody](d16-runtime-custody.md). They add no product command or dependency.
The observer requires macOS arm64; its protocol uses `D16/1 ` records, separately
framed from libtest output. Build it without starting it:

```sh
cargo test --locked -p hf-platform --test d16_process_observer --no-run
```

The guardian must use the exact built executable path and SHA-256, along with
the separately pinned ordinary release ctl. Do not run the ignored test manually
with ambient stdin: its bounded private pipe is owned by `Observer`. Pure policy
and mock pipe/control tests are included in the normal Python discovery and
`d16_policy_tests` integration target. A successful test suite establishes no
healthy process custody or ENOSPC qualification; those need separately recorded
live cases. No D16 support module mounts, fills or tears down a volume.

Use Python 3.11 or newer for the driver. From this checkout, select a private,
canonical evidence directory outside the repository with a short path: each
generated Unix control-socket path must fit within 100 encoded bytes. Supply
independently verified executable digests and the release ctl's source revision:

```sh
PYTHONPATH=tests python3 -m d16_runtime.driver \
  --ctl /absolute/pinned/harflow-ctl --ctl-sha256 CTL_SHA256 \
  --subject-source-commit CTL_SOURCE_REVISION \
  --observer /absolute/built/d16_process_observer --observer-sha256 OBSERVER_SHA256 \
  --evidence /absolute/short/private/evidence --mode normal
```

Run `--mode disconnect` separately only after the normal case settles. It closes
the driver's control pipe at the registration barrier while retaining the real
guardian child handle through cleanup. It does not kill the driver or simulate
all supervisor crashes. Each invocation preserves a private audit and receipt;
a pass requires the expected measurement, settled cleanup and actual guardian
exit. On any preserved or unknown result, inspect that case before another run.
No mode arms a filesystem fault. Driver-loss EOF and bounded fake abortion are
fixture cleanup, not product cancellation or settlement evidence.

`--mode output-control` selects one separate no-image healthy stdout control.
The selected mode is pinned in `spec.json`. It waits for a published schema-9,
ownership-v1 lifecycle init checkpoint, releases four bounded nonce-tagged stdout frames,
records the fake's pipe-write reply and a second raw/lifecycle checkpoint, then
releases the result. The new phase has one absolute 90-second deadline within
the case budget, checks driver liveness throughout waits and before releases,
and uses cooperative closure plus observations only on cleanup. It requests no
observer signals. A live or unknown survivor preserves the case. Query-only
SQLite access may rebuild scratch shared memory. These observations prove
neither an in-memory writer acknowledgement nor crash durability, individual
syncs, ENOSPC attribution, mounted layout or fault qualification.
