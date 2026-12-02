"""Initializer receipt and holder refusals remain bounded and fail closed."""
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import mounted
from d16_runtime.policy import CustodyError


class _Host:
    def __init__(self, results):
        self.results = list(results)
        self.calls = []
        self.events = []

    def run(self, argv, timeout, stdin=b"", allowed=(0,)):
        self.calls.append((argv, timeout, stdin, allowed))
        return self.results.pop(0)

    def journal(self, event, **values):
        self.events.append((event, values))


class MountedInitializeTests(unittest.TestCase):
    def test_wrong_seed_response_refuses_before_state_or_holder_probe(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            host = _Host([{"stdout": b"{}\n", "stderr": b"", "code": 0}])
            with self.assertRaisesRegex(CustodyError, "initializer response differs"):
                mounted._initialize(host, {}, base)
        self.assertEqual(len(host.calls), 1)
        self.assertEqual(host.calls[0][2], b"{}")
        self.assertEqual(host.calls[0][0][1], "initialize_empty")

    def test_nonempty_initializer_holder_refuses_after_exact_seed(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            host = _Host([{"stdout": b"null\n", "stderr": b"", "code": 0},
                          {"stdout": b"707\n", "stderr": b"", "code": 1}])
            with mock.patch.object(mounted, "initialized_state", return_value={
                    "generation": "a" * 32, "database_identity": [1, 2], "root": {}}):
                with self.assertRaisesRegex(CustodyError, "initializer holders visible or unknown"):
                    mounted._initialize(host, {}, base)
        self.assertEqual(host.calls[0][2], b"{}")
        self.assertEqual(host.calls[1][0][:3], ["/usr/sbin/lsof", "-t", "+D"])
        self.assertEqual(host.calls[1][3], (1,))


if __name__ == "__main__":
    unittest.main()
