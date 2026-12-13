"""Skip markers and platform sets for tests that exercise macOS-only engine or host properties.

docs/linux-w02-tests.md lists the gated tests. Each marker names why the test cannot run
elsewhere.
"""
import platform
import sys
import unittest

_DARWIN = sys.platform == "darwin"
_DARWIN_ARM64 = _DARWIN and platform.machine() == "arm64"
_LINUX = sys.platform.startswith("linux")

# Where `state-recover` is served: macOS arm64 and Linux. Independent of the store reads.
RECOVERY_SUPPORTED = _DARWIN_ARM64 or _LINUX
# Where the store-backed reads are served: macOS arm64 and Linux (slice L2).
STORE_READS = _DARWIN_ARM64 or _LINUX
# Where the task-control paths (run, resume, cancel, register-artifact, task-artifacts) exist:
# macOS arm64 only, until the Linux slices L3 (artifacts), L6 (workflow save and delete) and
# L10 (run, resume, cancel) land.
CONTROL = _DARWIN_ARM64

needs_task_control = unittest.skipUnless(
    CONTROL,
    "the test runs run, resume, cancel, register-artifact, task-artifacts or workflow-save/"
    "delete, which need the macOS task runtime until the Linux slices L3, L6 and L10",
)

macos_sandbox = unittest.skipUnless(
    _DARWIN_ARM64,
    "the test confines the engine with sandbox-exec, which exists on macOS only",
)
