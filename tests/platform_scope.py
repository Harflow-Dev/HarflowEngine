"""Skip markers for tests that exercise macOS-only engine or host properties.

The Linux engine port is tracked as W02 (docs/linux-w02-tests.md lists the gated tests
per category). Each marker names why the test cannot run elsewhere.
"""
import sys
import unittest

_DARWIN = sys.platform == "darwin"

macos_platform_layer = unittest.skipUnless(
    _DARWIN,
    "store-backed ctl paths need the macOS lease and platform layer; "
    "Linux engine support is W02",
)
macos_recovery_proposal = unittest.skipUnless(
    _DARWIN,
    "recovery and archive layers are macOS-only until the W02 port; "
    "the verdict assertions are portable",
)
