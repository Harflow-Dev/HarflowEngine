# E2-W task-list watcher capability

## Scope and identity

C6 adds `task-list-watch.v1` immediately after `task-successors.v1` in the
canonical capability subsequence. The existing store-backed host gate advertises
it only on macOS arm64. Other platforms retain their existing capability list.
HarflowMCP remains the canonical contract owner until accepted O04.

This slice builds on C4 host composition at
`8af7485115f38ec4902d8e665c04149d1d6d1b0b` and C5 ordinary-writer conformance at
`35bb5f430faa92e5824ea47571dcd07e2749f682`. Its starting Rust source is
`0bf9f9c4ed7e3bde3daaea8241ee97f5d5cf70a9`.
[R02-W](R02-W.md) remains the historical foundation receipt. Current writer
participation and authority boundaries are recorded in
[task-list watch](../task-list-watch.md).

## Independent Python prerequisite

The independent conformance harness is pinned to HarflowMCP commit
`33e6a699e962c7e21447d88d1d9954529ca58d14`. The corrected canonical Python source is
`4314ea0dfe3b65f4fd12a4aa81a6f32ee55e8054`, with source archive SHA-256
`a713debf5fd4fb0d0bbcf515e763ec3c66455fc63aea443055da6f57c19b3586`.
The audited 381-entry fixture archive comes from
`14f0c1fe7e9f4734eb7b9a299b65666e0d4f72b8`, with manifest SHA-256
`bc4d4cf5d8caaab46020188075e68854e50cd16bfc77bab56fb25bbeb51af8c8`.
These inputs identify the scope of the comparison.

Both named Python source cases passed on that committed correction.

| Named case | Report SHA-256 |
| --- | --- |
| Lifecycle `task-list-watch` | `9f3375541f15c109d27a20f50ccf371c7857572a1d087240ef5029fba3e5ef1f` |
| E1 `watch.direct_caller_gate` | `e8b45c4c609fd42e91045678a548099656c2694d3b6a4ef3961ba978f39453c8` |

The lifecycle report retained the direct pending-watch witness, all four cursor
mutations and verified fixture cleanup. Its checked gate-release-to-reply interval
was 308.34 ms. E1 passed all 795 checks without unverified findings. The verifier
checked all 276 captured streams. Exact reports and the fixture audit are retained
in the workspace's `.claude-work/engine/e2/watcher/M2-VALIDATION.md`, under
`m2-validation.ElCiTt/parser-fixed-lifecycle.report.json` and
`m2-validation.ElCiTt/parser-fixed-e1.report.json`.

## Development validation

The integrated candidate built on macOS arm64. The exact `0.0.13+rust`
development executable had SHA-256 `2406f9b71b20c1d979d05a0544be301f5c1f1b1592b2facd57531d9fa88a30f4`.
The independent named lifecycle case `task-list-watch` passed against that
pinned executable using the local fake and private scratch. Its report
SHA-256 is `48232cc3a8099ec6f314c8d606936e6a7ab42bd5b684507777c8d2068706ea68`.

Two descriptor samples established that the direct watcher was pending
before gate release. The checked gate-release-to-reply interval was
134.95 ms. All four cursor mutations were verified, fixture cleanup
was successful, and the verifier checked all 104 captured streams.

The 18 interface tests, three native host tests, one ordinary-writer
test and 14 exact-executable handshake tests passed. The ordinary-writer
test verified 20 output-growth overlaps and six natural fixture identity
exits with zero kept or killed. Formatting, architecture, legacy-name
and whitespace checks passed. The unsupported-store list was verified
through the pure capability test on macOS arm64.

The exact logs and report are retained in the workspace evidence directory
`.claude-work/engine/e2/watcher/c6-validation.FNb4Tv`.

## Retained qualification gates

Capability advertisement records development support on macOS arm64. Release
artifact qualification, client runtime selection, integration, containment,
full R14 acceptance and final E2 exit retain their separate gates. The
comparison used a development executable and private scratch.
