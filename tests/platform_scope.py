"""Skip markers for tests that exercise macOS-only engine or host properties, and the
platform set where recovery is served.

docs/linux-w02-tests.md lists the gated tests. Each marker names why the test cannot run
elsewhere.
"""
import platform
import sys
import unittest

_DARWIN = sys.platform == "darwin"

# Where `state-recover` is served: macOS arm64 and Linux. Independent of the store reads.
RECOVERY_SUPPORTED = (_DARWIN and platform.machine() == "arm64") or sys.platform.startswith("linux")

macos_store_reads = unittest.skipUnless(
    _DARWIN,
    "the test also runs the store reads list, status, cancel or resume, which need the "
    "macOS lease and platform layer until the Linux store-read slice (L2)",
)
