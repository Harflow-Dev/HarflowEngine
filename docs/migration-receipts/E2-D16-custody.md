# E2 D16: healthy runtime-custody qualification

On December 2, 2026, the test-only D16 custody foundation at `1ceebc34aa96c7157512d139fc73425e2ccbdc5c` passed
fresh healthy completion and driver-control disconnect on macOS arm64. Both cases
observed settled cleanup and actual guardian exit 0, without sending an external
cleanup signal or arming a filesystem fault. This is development custody evidence;
it does not accept E2/R14 or qualify runtime ENOSPC.

## Observed cases

| Case | Observations of the registered fake | Cleanup | Guardian exit |
| --- | --- | --- | --- |
| Healthy completion | dead | settled | 0 |
| Driver control-pipe disconnect | unknown, then dead within existing grace | settled | 0 |

Both cases also positively observed the registered writer and owner dead. The
observer retained the same sealed role identities throughout. Unknown was never
classified as exit and never granted a signal. The guardian waited on its actual
direct command/helper children; it did not acquire wait authority over detached
grandchildren. Read-only final OS inspection, under the same boot identity, found
none of either case's registered, guardian or observer PIDs and no scratch-root
holders or inspection warnings. The shared build lane was free.

The bounded-observation change uses the existing grace/phase/lifetime deadline.
Persistent unknown and protocol failures still preserve the case. Signal grants,
identity registration, writer-before-owner order and budgets are unchanged. See
[the custody design](../d16-runtime-custody.md) and
[development instructions](../development.md#d16-test-only-custody-support).

## Exact artifacts and checks

- Ordinary release subject: source `926bbd6b4e3c3b6b7aea19a13129122eef588ca2`;
  SHA-256 `2687f7d2fb5c2e3795ad9ffad842834bfe0bc4d2e8e1d4e3fd5f034780e1a1d5`.
- Test-only observer: source `a54586bb63095bf17f00276151544bfed9579ab1`;
  SHA-256 `25ab0752dddf69b2cd14febbebb81565a5b316b837fdf689bcbaf726b3ada5b7`. This is an integration-test executable,
  not a shipping engine mode or a debug fault seam in the release subject.
- Python custody source: `1ceebc34aa96c7157512d139fc73425e2ccbdc5c`. Both run manifests' Python source digests
  matched each other and the committed files. Native observer sources also matched
  their pinned artifact's source manifest.
- Platform: `macOS-26.6.2-arm64-arm-64bit-Mach-O`; driver Python `3.13.5`.
- Final affected Python suite: 35 mocked tests passed; legacy-name and whitespace
  checks passed. The unchanged native foundation previously passed six actual
  Rust policy tests, strict Clippy, formatting and architecture checks. It was not
  rebuilt or retested for this Python-only observation change.
- The additional native review round was explicitly authorized by the owner and
  approved the bounded-observation change. Earlier failed attempts remain failed
  evidence; the two passing cases above are fresh post-fix runs.

## Scope limits

The disconnect case closes the driver's control pipe while retaining its actual
guardian child handle. It does not kill the whole driver or simulate every crash.
The fake exits through its independent abort channel. Neither case needed live
TERM/KILL cleanup, so those kernel-signal paths are not live-qualified here.
Existing non-atomic identity-check/PID-signal limits remain as documented.

No image was mounted or filled. This does not establish engine syscall ENOSPC,
failed OS sync, power-loss durability, exact T0/terminal fault coverage, arbitrary
descendant containment, product cancellation or product settlement guarantees.
Runtime output/state exhaustion and their own exact-candidate evidence remain
separate work. No capabilities, contracts, installed engine, live user state,
S4 seals, publication or aggregate acceptance changed.

## Local evidence

Raw artifacts are outside the product repository and may be unavailable in a
standalone clone. The portable identities and scope above do not depend on those
paths for building or running the product.

- [Normal completion log](../../../.claude-work/engine/e2/d16/custody-normal-run3.log)
- [Disconnect log](../../../.claude-work/engine/e2/d16/custody-disconnect-run3.log)
- [Artifact and source manifest](../../../.claude-work/engine/e2/d16/custody-qualification-artifacts.json)
- [Final process/holder checks](../../../.claude-work/engine/e2/d16/custody-qualification-final-check.json)
- [Affected mocked test log](../../../.claude-work/engine/e2/d16/custody-observation-tests.log)
