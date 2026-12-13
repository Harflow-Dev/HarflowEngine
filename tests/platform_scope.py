"""Skip markers for tests that exercise macOS-only engine or host properties.

docs/linux-w02-tests.md lists the gated tests. Each marker names why the test cannot run
elsewhere.
"""
import sys
import unittest

_DARWIN = sys.platform == "darwin"

macos_store_reads = unittest.skipUnless(
    _DARWIN,
    "the test also runs the store reads list, status, cancel or resume, which need the "
    "macOS lease and platform layer until the Linux store-read slice (L2)",
)
