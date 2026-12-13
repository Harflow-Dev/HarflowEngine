# Lifecycle conformance

HarflowEngine runs the external lifecycle conformance harness from HarflowMCP against the
freshly built Rust `harflow-ctl`. The run is information only. It receives no independently
supplied release identity, so its report is never `acceptance_eligible` and it is not
acceptance evidence for a release. It needs macOS on arm64 (the harness observer uses
kqueue, `LOCAL_PEERPID` and `ps`); other platforms skip the run. The digest test runs on
every platform that executes the Python suite. Windows does not run the Python suite.

The adapter lives in HarflowEngine rather than in `HarflowMCP/conformance` as the completion
plan's E2 text says. This was decided by the coordinator on 2026-12-13.

## What is vendored

Everything is copied byte for byte and is never patched.

- `tests/conformance/`: the harness from HarflowMCP commit
  `3ce4b9d9f69b3ce6ac6320af549868942eb302ac`: the `conformance`, `e1` and `lifecycle`
  modules the lifecycle command imports, the fake `claude` executable
  (`claude_fake/fake_claude.py`) and its recordings. It has no README and no other profiles.
  The directory is a Python package so the unmodified relative imports resolve with `tests/`
  as the working directory.
- `tests/conformance-contracts/14f0c1fe/contracts/v1/`: the contracts bundle at HarflowMCP
  commit `14f0c1fe7e9f4734eb7b9a299b65666e0d4f72b8`, which the vendored `oracles.py` pins by
  manifest digest. It is separate from `tests/fixtures/contracts-v1`.
- `tests/conformance-provenance.json`: both commits, the manifest digest, the pinned
  `product_version`, and every vendored file with its size and SHA-256.

`.gitattributes` marks both trees `-text`, so line endings are never normalized.
`tests/test_conformance_vendored.py` verifies the inventory and digests, that the manifest and
recordings digests equal the constants in the vendored harness, and that no bytecode is tracked.

## Running

The suite runs it as part of `python3 -m unittest discover -s tests`
(`tests/test_conformance_lifecycle.py`). It builds `harflow-ctl` (or uses the binary named by
`HARFLOW_ENGINE_BIN`), runs the eight cases (`refusals`, `complete`, `nonzero`,
`detached-resume`, `cancel`, `owner-death`, `pre-state-run`, `task-list-watch`) in a new
session with a 900 s bound, and asserts exit 0, `complete`, `all_passed`,
`acceptance_eligible` false, seam `path-fake` and no extra environment keys. The run takes
about 50 s. It uses a temporary root of at most 40 bytes under `/private/tmp` so observer
socket paths stay short. On failure the root is kept and printed. On timeout the process
group is signalled, then processes whose command line contains the temporary root. A process
that escaped without the root in its argv is left to its own lifetime.

To run one case by hand, from `tests/`:

```sh
cd tests
python3 -B -m conformance.lifecycle --engine-bin "$BIN" --engine-sha256 "$(shasum -a 256 "$BIN" | cut -d' ' -f1)" \
  --seam path-fake --product-version 0.0.13 \
  --manifest conformance-contracts/14f0c1fe/contracts/v1/manifest.json \
  --manifest-sha256 bc4d4cf5d8caaab46020188075e68854e50cd16bfc77bab56fb25bbeb51af8c8 \
  --output /private/tmp/hfp30.manual --invocation-id "$(python3 -c 'import uuid;print(uuid.uuid4().hex)')" \
  --case complete
```

`--output` must not exist. Run the module with `--help` to list the case selection options.

## Re-vendoring

Copy the same file set from a named HarflowMCP commit with `git archive`, update the commits,
digests and file lists in `tests/conformance-provenance.json`, and update `product_version`
deliberately with the release line. If the new harness pins a different contracts bundle,
vendor that commit's `contracts/v1` into a new `tests/conformance-contracts/<short-commit>/`
directory.

## Engine-owned cases

Cases for paths added later (messaging, approvals, workflows, resources, scratch) go in a
sibling package `tests/conformance_engine/` that reuses the vendored primitives. The vendored
trees are not edited to add them.
