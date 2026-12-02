# D16 healthy stdout capture control

On December 2, 2026, the test-only `output-control` mode at
`882f91d86b85a3b1617c3a640190dee0a989db73` passed on macOS arm64 under UID 503
using Python 3.13.5 and a private ordinary filesystem fixture. The pinned
release engine and test observer were reused from the
[healthy custody qualification](E2-D16-custody.md). Their executable digests,
the copied fake and the full Python harness source manifest were verified.

| Checkpoint before result release | Stdout raw and committed offset | Lifecycle revision | Stderr bytes |
| --- | ---: | ---: | ---: |
| Baseline after init | 121 | 3 | 0 |
| After the four controlled stdout frames | 921 | 7 | 0 |

The authenticated fake reported 800 completed pipe bytes. The separate
query-only lifecycle snapshots showed matching offsets, stable ownership
revision 2 and phase SpawnObserved, and no committed result, exit, drain,
loss, gap or truncated event projection. The independently read raw prefixes
and hashes matched the audit. The task reported completed after the result
gate. The guardian exited 0 with settled cleanup and no signal request.
Same-boot process and file-holder checks found none of the 14 recorded PIDs
and no holders of the case state. The shared lane released.

The first run failed closed before releasing either gate. It wrote the 121-byte
init frame, then timed out because the test read the fixture-only capture
table. Its custody settled and the failure remains in the evidence archive.
The corrected test reads the ordinary writer's lifecycle publication. Astra
and Opus approved the corrected patch. The committed files differ from that
patch only by removal of two trailing blank-line regions in test files. The
final 59 D16 Python tests, legacy-name check and staged whitespace check passed.

This provides a healthy control on one filesystem. Qualification of mounted
layout, independent writer file-descriptor and syscall attribution, runtime
ENOSPC, individual syncs, crash durability and TERM/KILL remains pending.
The next mounted control requires a pinned scratch initializer, an isolated
disposable output image, an exact custody/evidence plan and the owner's run
authorization. Any later fault must independently identify errno 28 at the
original registered writer and its exact stdout descriptor during the
controlled interval.

## Local evidence

- [Passing audit](../../../.claude-work/engine/e2/d16/output-control-u503.V5kUOa/run2/custody.jsonl)
- [Verified measurements](../../../.claude-work/engine/e2/d16/output-control-u503.V5kUOa/run2/verified-output.json)
- [Passing source manifest](../../../.claude-work/engine/e2/d16/output-control-u503.V5kUOa/run2/spec.json)
- [Same-boot custody checks](../../../.claude-work/engine/e2/d16/output-control-u503.V5kUOa/run2/final-os-check.json)
- [First-run receipt](../../../.claude-work/engine/e2/d16/output-control-u503.V5kUOa/run1/receipt.json)
- [First-run lifecycle diagnosis](../../../.claude-work/engine/e2/d16/output-control-u503.V5kUOa/run1/ordinary-lifecycle-diagnosis.json)
- [Final Python suite](../../../.claude-work/engine/e2/d16/output-control-u503.V5kUOa/python-tests-final.log)
