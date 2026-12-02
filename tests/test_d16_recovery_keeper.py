"""Mock-only keeper failure custody and successful D orphan cases."""
import contextlib
import json
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from d16_runtime import recovery_keeper
from d16_runtime.policy import CustodyError


class KeeperCustodyTests(unittest.TestCase):
    def children(self):
        values = []
        for pid in (1101, 1102):
            child = mock.Mock()
            child.pid = pid
            child.stdin.closed = False
            values.append(child)
        return values

    def run_owner_failure(self, *, startup_failure):
        children = self.children()
        nonce = "a" * 32
        deadline = time.monotonic() + 30
        args = SimpleNamespace(case="A", nonce=nonce, deadline=deadline)
        writer_ready = json.dumps({"nonce": nonce, "event": "ready",
                                   "role": "writer", "pid": children[0].pid}).encode()
        fake_ready = json.dumps({"nonce": nonce, "event": "ready",
                                 "role": "fake", "pid": children[1].pid}).encode()
        records = [writer_ready, CustodyError("control EOF")] if startup_failure else [
            writer_ready, fake_ready]
        popen = mock.Mock(side_effect=children)
        waited = []
        with tempfile.TemporaryDirectory() as directory, contextlib.chdir(directory), \
             mock.patch.object(recovery_keeper.signal, "signal"), \
             mock.patch.object(recovery_keeper.subprocess, "Popen", popen), \
             mock.patch.object(recovery_keeper, "read_record", side_effect=records), \
             mock.patch.object(recovery_keeper, "read_action",
                               side_effect=CustodyError("control EOF")), \
             mock.patch.object(recovery_keeper, "actual_wait",
                               side_effect=lambda child, limit: waited.append(child.pid) or 0), \
             mock.patch.object(recovery_keeper, "frame"):
            with self.assertRaisesRegex(CustodyError, "control EOF"):
                recovery_keeper.owner(args)
            receipt = json.loads(Path("keeper-custody.jsonl").read_text().strip())
        self.assertEqual(popen.call_count, 2)
        self.assertEqual(set(waited), {child.pid for child in children})
        for child in children:
            child.stdin.close.assert_called_once_with()
            child.terminate.assert_not_called()
            child.kill.assert_not_called()
        self.assertEqual(receipt["event"], "owner-final-custody")
        self.assertFalse(receipt["generic_signals"])
        self.assertEqual({row["pid"] for row in receipt["records"]},
                         {child.pid for child in children})
        self.assertTrue(all(row["state"] == "owner-reported-actual-wait"
                            for row in receipt["records"]))

    def test_partial_startup_retains_and_waits_every_created_child(self):
        self.run_owner_failure(startup_failure=True)

    def test_control_eof_after_full_startup_retains_and_waits_every_child(self):
        self.run_owner_failure(startup_failure=False)

    def test_successful_case_d_journals_only_the_declared_orphan_exception(self):
        children = self.children()
        nonce = "b" * 32
        deadline = time.monotonic() + 30
        args = SimpleNamespace(case="D", nonce=nonce, deadline=deadline)
        ready = [json.dumps({"nonce": nonce, "event": "ready", "role": role,
                             "pid": children[index].pid}).encode()
                 for index, role in enumerate(("writer", "fake"))]
        waited = []
        with tempfile.TemporaryDirectory() as directory, contextlib.chdir(directory), \
             mock.patch.object(recovery_keeper.signal, "signal"), \
             mock.patch.object(recovery_keeper.subprocess, "Popen", side_effect=children), \
             mock.patch.object(recovery_keeper, "read_record", side_effect=ready), \
             mock.patch.object(recovery_keeper, "read_action", side_effect=("finish-fake", "abandon")), \
             mock.patch.object(recovery_keeper, "send"), \
             mock.patch.object(recovery_keeper, "actual_wait",
                               side_effect=lambda child, limit: waited.append(child.pid) or 0), \
             mock.patch.object(recovery_keeper, "frame"):
            self.assertEqual(recovery_keeper.owner(args), 0)
            receipt = json.loads(Path("keeper-custody.jsonl").read_text().strip())
        self.assertEqual(waited, [children[1].pid])
        self.assertEqual(receipt["generic_signals"], False)
        records = {row["role"]: row for row in receipt["records"]}
        self.assertEqual(records["writer"]["state"], "intentional-D-orphan")
        self.assertEqual(records["writer"]["independent_deadline"], deadline - 2)
        self.assertEqual(records["fake"]["state"], "owner-reported-actual-wait")
        children[0].stdin.close.assert_not_called()
        children[0].wait.assert_not_called()
        for child in children:
            child.terminate.assert_not_called()
            child.kill.assert_not_called()

    def test_a_b_owner_waits_are_retained_as_actual_kernel_results(self):
        for case, expected in (("A", (-15, -15)), ("B", (-9, -9))):
            with self.subTest(case=case):
                children = self.children()
                args = SimpleNamespace(case=case, nonce="c" * 32,
                                       deadline=time.monotonic() + 30)
                waits = {}
                actions = ("finish-fake", "reap-writer", "finish")
                timeline = []

                def actual_wait(child, _deadline):
                    timeline.append(("wait", child.pid))
                    return expected[0] if child is children[0] else 0

                with mock.patch.object(recovery_keeper, "read_action", side_effect=actions), \
                     mock.patch.object(recovery_keeper, "send") as send, \
                     mock.patch.object(recovery_keeper, "actual_wait", side_effect=actual_wait), \
                     mock.patch.object(recovery_keeper, "frame"):
                    code, orphan = recovery_keeper.owner_loop(
                        args, {"writer": children[0], "fake": children[1]}, waits)
                self.assertEqual((code, orphan), (0, False))
                self.assertEqual(waits, {"fake": 0, "writer": expected[0]})
                self.assertEqual([call.args[2] for call in send.call_args_list], ["finish"])
                self.assertEqual([pid for event, pid in timeline if event == "wait"],
                                 [children[1].pid, children[0].pid])

    def test_case_b_sets_resistant_term_policy_and_control_eof_is_watchdog(self):
        args = SimpleNamespace(case="B", role="writer", nonce="d" * 32,
                               deadline=time.monotonic() + 30)
        with mock.patch.object(recovery_keeper.signal, "signal") as disposition, \
             mock.patch.object(recovery_keeper, "frame"), \
             mock.patch.object(recovery_keeper, "read_action",
                               side_effect=CustodyError("control EOF")):
            self.assertEqual(recovery_keeper.leaf(args), recovery_keeper.WATCHDOG)
        disposition.assert_called_once_with(recovery_keeper.signal.SIGTERM,
                                            recovery_keeper.signal.SIG_IGN)

    def test_case_a_sets_responsive_term_disposition(self):
        args = SimpleNamespace(case="A", role="writer", nonce="f" * 32,
                               deadline=time.monotonic() + 30)
        with mock.patch.object(recovery_keeper.signal, "signal") as disposition, \
             mock.patch.object(recovery_keeper, "frame"), \
             mock.patch.object(recovery_keeper, "read_action", return_value="finish"):
            self.assertEqual(recovery_keeper.leaf(args), 0)
        disposition.assert_called_once_with(recovery_keeper.signal.SIGTERM,
                                            recovery_keeper.signal.SIG_DFL)

    def test_case_d_writer_ignores_control_eof_until_bounded_self_exit(self):
        class Clock:
            now = 0.0

            def sleep(self, duration):
                self.now += duration

        clock = Clock()
        args = SimpleNamespace(case="D", role="writer", nonce="e" * 32, deadline=.5)
        with mock.patch.object(recovery_keeper.signal, "signal") as disposition, \
             mock.patch.object(recovery_keeper, "frame"), \
             mock.patch.object(recovery_keeper.time, "monotonic", side_effect=lambda: clock.now), \
             mock.patch.object(recovery_keeper.time, "sleep", side_effect=clock.sleep), \
             mock.patch.object(recovery_keeper, "read_action") as read_action:
            self.assertEqual(recovery_keeper.leaf(args), recovery_keeper.WATCHDOG)
        disposition.assert_called_once_with(recovery_keeper.signal.SIGTERM,
                                            recovery_keeper.signal.SIG_DFL)
        read_action.assert_not_called()


if __name__ == "__main__":
    unittest.main()
