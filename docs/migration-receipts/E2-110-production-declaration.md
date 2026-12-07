# E2 #110 — production background declaration

December 7, 2026. Implementation and local development evidence; not final qualification.

## Scope and provenance

Base: `388537d1b7604abe56d226c779781f582701f091`.
Canonical owner: HarflowMCP, local commit
`3ce4b9d9f69b3ce6ac6320af549868942eb302ac` (preceded by `cf41025`).
Its `task-result-v1` candidate manifest SHA-256 is
`890d6af3a3fc992ddb0eec96e1b70f6a69ca411c62f072e34273dfd92933eab7`.
Python runtime behavior and the shared contract bundles are unchanged.

The Claude run surface accepts `--background-requirement required|incidental`,
including the existing equals syntax. Omission records Required. New declarations
use HFTI v4 with immutable configuration binding; historical v2 remains conservative.
Fixture v3 does not authorize production admission. Required leaves background
tracking and idle handling disabled. Incidental resolves exactly 600000 ms at launch.
The capability is `run-background-requirement.v1` under the existing platform gate.

Exact prepared bytes survive dispatch, HFTW v2 and the original writer. Participant
inventories and control/read paths handle legacy and declared records independently.
A selective stop requires exactly one open task and a fresh OS request identifier;
it is never retried. Existing original-publication stop witnesses remain required.

Ordinary natural completion is a separate positive path for declared incidental
runs with zero or entirely successful background obligations. It requires current,
result-last, complete, lossless evidence, exit zero and reconciled input. Registered
stop evidence cannot enter that path. Storage validates zero failed items separately
from the stopped path's exactly one failed item. Both positive paths atomically check
pending/adopted cancellation; stored natural and stopped evidence both reread strictly.
Natural summaries match the admitted terminal result. No resource-release authority
is added. See [maintained behavior](../background-requirement.md).

## Observed final verification

- Workspace strict all-target Clippy, architecture, naming, formatting and diff checks passed.
- Storage: 973 passed, 17 existing ignored entries.
- Host: 129 top-level cases passed in fresh processes. Existing cancellation wrappers
  retain their own subprocess isolation. The default ignored catalog remains unchanged.
- Interfaces: 732 passed in the remaining-suite run; two independently reproduced
  baseline history-brief failures were explicitly filtered from that rerun.
- Public ctl/owner/writer fake-agent integration: 11 passed, including the explicitly
  selected incidental case, default execution and process-custody checks.
- Canonical MCP candidate conformance: 48 passed; generation, private-reference,
  legacy-name and diff checks passed after the final equals-syntax correction.

The tested host unit executable SHA-256 was
`7bb7776637b7ea5f278102cdb52c5affcaab6d1c0cd96d963e67f27326bda9a6`.
The development public ctl SHA-256 was
`ebf5619bfbb23645556d8776d3d1cb1ae02fce3936341fb244c0bdf27837f5a8`.
These are development subjects, not frozen release artifacts.

The normal monolithic host invocation encountered the existing 256-entry process-local
lease registry bound. The final fresh-process run avoids that test-composition limit
without changing production limits or assertions.

Python discovery ran 2309 tests: 23 failures, 27 errors, 3 skips and 3 expected failures.
All 50 reported failure/error entries reproduced when the 36 affected methods ran
against an immutable archive of the base commit with a separate build target. They
cover D16 fixture/UID/path guards and existing status/snapshot/sandbox expectations.
The two history-brief failures also reproduced on that base. The aggregate suites
are not claimed green; original failure logs and comparisons are retained in the
workspace validation record.

## Review and remaining gates

Independent native reviews covered the plan, immutable declarations and writer
handoff, natural publication, and the final disjoint reader validation. Two independent
source diagnoses distinguished fixture framing mistakes from the natural-publication
gap. Accepted findings were corrected, and affected checks reran after the final fix.

The task-result candidate is not a synchronized public result-projection adoption;
Rust still vendors its existing 0.0.13 bundle. No provider probe, final freeze,
S3/S4/D16 final-candidate qualification, seal change, push, release, cutover or contract
ownership transfer occurred. Earlier qualification receipts do not qualify this source.
