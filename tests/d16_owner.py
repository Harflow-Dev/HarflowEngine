"""Test support: run D16 custody checks against the account that owns the test files."""
import os
import unittest
from unittest import mock

from d16_runtime import policy


def use_current_owner():
    """Make the runtime's private-owner checks accept the uid running the tests.

    Call from setUpModule before any os.getuid mock is entered; the patch is undone
    through unittest.addModuleCleanup.
    """
    patcher = mock.patch.object(policy, 'OWNER_UID', os.getuid())
    patcher.start()
    unittest.addModuleCleanup(patcher.stop)
