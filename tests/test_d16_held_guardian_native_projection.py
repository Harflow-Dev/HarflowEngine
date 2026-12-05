"""Fake-only observer original waits and strict raw-roster decoding."""

import os
import subprocess
import unittest
from collections import deque

from d16_runtime import held_guardian_host_io as host_io
from d16_runtime.held_guardian_host_io import ObserverChild
from d16_runtime.held_writer_final_evidence import decode_final_evidence
from d16_runtime.policy import CustodyError
from test_d16_held_guardian_native_wait import NativeWaitFixture
from test_d16_held_writer_final_evidence import Fixture


class ObserverNativeWaitTests(NativeWaitFixture):
    def acquire_observer(self):
        argv = [str(self.spec["observer"]), "--exact", "d16_observer_server", "--ignored",
                "--nocapture", "--test-threads=1"]
        env = {"PATH": "/usr/bin:/bin", "RUST_TEST_NOCAPTURE": "1"}
        return host_io.Registry(self.spec, self.effects).acquire(
            argv, env, 20.0, kind="observer")

    def test_observer_proxy_uses_same_native_wait_for_poll_and_wait(self):
        self.raw_waits = deque(((0, 0), (0, 0)))
        owned = self.acquire_observer()
        proxy = ObserverChild(owned.child, lambda: 1.0, lambda: 2.0, owned=owned)
        self.assertIsNone(proxy.poll())
        with self.assertRaises(subprocess.TimeoutExpired):
            proxy.wait(timeout=0)
        self.assertEqual(self.wait_calls, [(731, os.WNOHANG), (731, os.WNOHANG)])
        self.assertEqual(self.child.poll_calls, 0)
        self.assertEqual(self.child.wait_calls, 0)
        self.assertEqual(owned.native_wait.raw_result, (0, 0))

    def test_observer_early_terminal_is_cached_without_second_reap(self):
        self.raw_waits = deque(((731, 0),))
        owned = self.acquire_observer()
        proxy = ObserverChild(owned.child, lambda: 1.0, lambda: 2.0, owned=owned)
        self.assertEqual(proxy.poll(), 0)
        self.assertEqual(proxy.wait(timeout=1), 0)
        self.assertEqual(proxy.poll(), 0)
        self.assertEqual(self.wait_calls, [(731, os.WNOHANG)])
        self.assertEqual(self.child.wait_calls, 0)

    def test_observer_wait_interruption_keeps_raw_pending_and_no_fallback(self):
        error = KeyboardInterrupt("observer original wait interrupted")
        wait_calls = []
        def interrupted_wait(pid, flags):
            wait_calls.append((pid, flags))
            return (0, 0) if len(wait_calls) == 1 else (_ for _ in ()).throw(error)
        effects = self.effects.__class__(self.spec, self, os_api=self.os_api, popen=self.popen,
            clock=lambda: 1.0, clock_ns=lambda: 1_000_000_000,
            pause=lambda _seconds: None,
            native_wait={**self.native_config(), "waitpid": interrupted_wait})
        registry = host_io.Registry(self.spec, effects)
        argv = [str(self.spec["observer"]), "--exact", "d16_observer_server", "--ignored",
                "--nocapture", "--test-threads=1"]
        owned = registry.acquire(argv, {"PATH": "/usr/bin:/bin", "RUST_TEST_NOCAPTURE": "1"},
            20.0, kind="observer")
        proxy = ObserverChild(owned.child, lambda: 1.0, lambda: 2.0, owned=owned)
        self.assertIsNone(proxy.poll())
        with self.assertRaises(KeyboardInterrupt) as caught:
            proxy.poll()
        self.assertIs(caught.exception, error)
        self.assertIs(self.interruption.original, error)
        self.assertEqual(self.child.wait_calls, 0)
        self.assertEqual(wait_calls, [(731, os.WNOHANG), (731, os.WNOHANG)])
        self.assertEqual(owned.native_wait.raw_result, (0, 0))
        reads, closes = len(self.os_api.read_calls), self.child.stdin.close_calls
        with self.assertRaises(KeyboardInterrupt) as later:
            proxy.poll()
        self.assertIs(later.exception, error)
        with self.assertRaises(KeyboardInterrupt) as acquisition:
            registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertIs(acquisition.exception, error)
        self.assertEqual(wait_calls, [(731, os.WNOHANG), (731, os.WNOHANG)])
        self.assertEqual(len(self.os_api.read_calls), reads)
        self.assertEqual(self.child.stdin.close_calls, closes)
        self.assertEqual(len(self.popen.calls), 1)


class StrictRawRosterTests(unittest.TestCase):
    @staticmethod
    def add_raw_roster(fixture):
        rows = []
        for item in fixture.retained["originals"]:
            status = 256 if item["argv"][:1] == ["/usr/sbin/lsof"] else 0
            row = dict(original=item["original"], pid=item["pid"],
                raw_result=[item["pid"], status], returncode=1 if status else 0,
                refused=False, reason=None, refusal_recorder_error=None,
                recorder_error=None, events={"native-wait": dict(pid=item["pid"],
                    raw=[item["pid"], status], returncode=1 if status else 0)})
            item["native_wait"] = dict(row, raw_result=list(row["raw_result"]),
                events={key: dict(value, raw=list(value["raw"]))
                        for key, value in row["events"].items()})
            if item["kind"] == "observer":
                fixture.retained["observer"]["native_wait"] = dict(item["native_wait"])
            rows.append(row)
        fixture.retained["raw_guardian_roster"] = rows
        fixture.refresh()

    def test_strict_mode_accepts_complete_raw_roster_and_legacy_mode_keeps_v1_shape(self):
        legacy = Fixture()
        self.assertTrue(decode_final_evidence(**legacy.args()).guardian_return_allowed)
        self.assertNotIn("raw_guardian_roster", legacy.retained)

        fixture = Fixture()
        self.add_raw_roster(fixture)
        result = decode_final_evidence(**fixture.args(), require_raw_guardian_roster=True)
        self.assertTrue(result.guardian_return_allowed)

    def test_strict_mode_rejects_missing_duplicate_and_inconsistent_raw_roster(self):
        mutations = (
            lambda f: f.retained.pop("raw_guardian_roster"),
            lambda f: f.retained["raw_guardian_roster"].append(
                dict(f.retained["raw_guardian_roster"][0])),
            lambda f: f.retained["raw_guardian_roster"][0].update(raw_result=[999, 0]),
            lambda f: f.retained["raw_guardian_roster"][0].update(returncode=3),
            lambda f: f.retained["originals"][1].update(wait_result=3),
            lambda f: f.retained["observer"].update(wait_result=3),
            lambda f: f.retained["observer"].update(stderr_eof=False),
            lambda f: f.retained["originals"][1].update(stdout_eof=False),
            lambda f: f.retained["originals"][1]["native_wait"].update(returncode=3),
        )
        for mutate in mutations:
            with self.subTest(mutation=mutate):
                fixture = Fixture()
                self.add_raw_roster(fixture)
                mutate(fixture)
                fixture.refresh()
                with self.assertRaises(CustodyError):
                    decode_final_evidence(**fixture.args(), require_raw_guardian_roster=True)

    def test_strict_roster_cap_is_independent_from_legacy_original_limit(self):
        fixture = Fixture()
        self.add_raw_roster(fixture)
        originals = fixture.retained["originals"]
        extra = []
        for offset in range(254):
            item = dict(originals[1])
            original, pid = 9000 + offset, 9000 + offset
            item.update(original=original, pid=pid)
            status = 0
            row = dict(original=original, pid=pid, raw_result=[pid, status],
                returncode=0, refused=False, reason=None, refusal_recorder_error=None,
                recorder_error=None, events={"native-wait": dict(pid=pid,
                    raw=[pid, status], returncode=0)})
            item["native_wait"] = dict(row, raw_result=[pid, status],
                events={"native-wait": dict(row["events"]["native-wait"])})
            extra.append((item, row))
        fixture.retained["originals"] = [originals[0], *
            [item for item, _row in extra], *originals[1:]]
        fixture.retained["raw_guardian_roster"] = [
            fixture.retained["raw_guardian_roster"][0],
            *[row for _item, row in extra],
            *fixture.retained["raw_guardian_roster"][1:]]
        fixture.refresh()
        self.assertEqual(len(fixture.retained["originals"]), 259)
        with self.assertRaisesRegex(CustodyError, "raw roster size"):
            decode_final_evidence(**fixture.args(), require_raw_guardian_roster=True)


if __name__ == "__main__":
    unittest.main()
