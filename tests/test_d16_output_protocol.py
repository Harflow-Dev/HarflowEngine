"""Bounded D16 fake protocol and cooperative cleanup regressions."""
import json
import socket
import tempfile
import threading
import unittest
from unittest import mock

from d16_runtime import fake_agent, output_control
from d16_runtime.policy import CustodyError, Identity
from d16_output_support import _Audit, _Guardian, _baseline, _checkpoint, _gated, _watch_commands


class OutputProtocolTests(unittest.TestCase):
    def test_stdout_capture_framing_requires_complete_bounded_json_lines(self):
        frame = {"type": "system", "subtype": "init"}
        data = json.dumps(frame).encode() + b"\n"
        self.assertEqual(output_control._frames({"stdout": {"data": data}}), [frame])
        for unsafe in (data[:-1], b"not-json\n", b"{" + b"x" * 16384 + b"}\n"):
            with self.subTest(unsafe=unsafe):
                with self.assertRaises(CustodyError):
                    output_control._frames({"stdout": {"data": unsafe}})
    def test_fake_watchdog_rejects_invalid_output_mode_sequences_over_socketpair(self):
        nonce = "a" * 32
        cases = (
            ("output-control", [nonce + " result"], False, False),
            ("output-control", [nonce + " output", nonce + " output"], True, False),
            ("output-control", [nonce + " output", nonce + " result"], True, False),
            ("output-control", ["b" * 32 + " output"], False, False),
            ("output-control", ["release"], False, False),
            ("normal", [nonce + " output"], False, False),
        )
        for mode, commands, gate_expected, result_expected in cases:
            with self.subTest(mode=mode, commands=commands):
                exits, gate, result, alive, _ = _watch_commands(mode, commands)
                self.assertEqual(exits, [74])
                self.assertEqual(gate, gate_expected)
                self.assertEqual(result, result_expected)
                self.assertFalse(alive)
    def test_reply_socket_eof_and_driver_disconnect_fail_closed(self):
        nonce = "f" * 32
        local, remote = socket.socketpair()
        guardian = _Guardian()
        guardian.spec["nonce"] = nonce
        guardian.control = local
        try:
            remote.close()
            with self.assertRaisesRegex(CustodyError, "fake control EOF"):
                output_control._reply(guardian, guardian.deadline)
        finally:
            local.close()

        local, remote = socket.socketpair()
        guardian = _Guardian()
        guardian.control = local
        reply = (nonce + " output-written 3\n").encode()
        guardian.driver.events = [False] * len(reply) + [True]
        try:
            remote.sendall(reply)
            with self.assertRaisesRegex(CustodyError, "driver EOF"):
                output_control._reply(guardian, guardian.deadline)
        finally:
            local.close()
            remote.close()
    def test_output_reply_nonce_and_byte_count_refusals_do_not_release_result(self):
        nonce = "c" * 32
        baseline_data = _baseline(nonce)
        replies = (
            ("wrong nonce", "b" * 32 + " output-written 3", "fake output reply differs"),
            ("zero bytes", nonce + " output-written 0", "fake output reply differs"),
            ("leading zero", nonce + " output-written 03", "fake output reply differs"),
            ("nondecimal", nonce + " output-written x", "fake output reply differs"),
            ("workload cap", nonce + " output-written " + str(65536 - len(baseline_data)),
             "stdout workload cap"),
        )
        baseline = _checkpoint(1, baseline_data, 1, len(baseline_data))
        for label, reply, reason in replies:
            with self.subTest(label=label):
                guardian = _Guardian()
                guardian.spec["nonce"] = nonce
                guardian.init_length = len(baseline_data)
                with mock.patch.object(output_control, "checkpoint", return_value=baseline), \
                     mock.patch.object(output_control, "_reply", return_value=reply.encode()):
                    with self.assertRaisesRegex(CustodyError, reason):
                        output_control.run_control(guardian)
                guardian.control.sendall.assert_called_once_with((nonce + " output\n").encode())
                guardian.completion.assert_not_called()
                self.assertEqual(guardian.control.sendall.call_count, 1)
    def test_controlled_stdout_frame_refusals_do_not_release_result(self):
        nonce = "d" * 32
        baseline_data = _baseline(nonce)
        baseline = _checkpoint(1, baseline_data, 1, len(baseline_data))
        frames = [json.loads(line) for line in _gated(nonce).splitlines()]
        for label in ("wrong id", "wrong session", "wrong content", "missing frame"):
            with self.subTest(label=label):
                values = json.loads(json.dumps(frames))
                if label == "wrong id":
                    values[1]["message"]["id"] = "unexpected"
                elif label == "wrong session":
                    values[1]["session_id"] = "different-session"
                elif label == "wrong content":
                    values[1]["message"]["content"] = []
                else:
                    values.pop()
                data = b"".join(json.dumps(frame).encode() + b"\n" for frame in values)
                gated = _checkpoint(2, data, 2, len(data))
                guardian = _Guardian()
                guardian.spec["nonce"] = nonce
                guardian.init_length = len(baseline_data)
                reply = (nonce + " output-written " + str(len(data) - len(baseline_data))).encode()
                with mock.patch.object(output_control, "checkpoint", side_effect=(baseline, gated)), \
                     mock.patch.object(output_control, "_reply", return_value=reply):
                    with self.assertRaises(CustodyError):
                        output_control.run_control(guardian)
                guardian.control.sendall.assert_called_once_with((nonce + " output\n").encode())
                guardian.completion.assert_not_called()
    def test_output_control_cleanup_never_requests_role_signals(self):
        from d16_runtime.guardian import Guardian

        for state in ("matching", "unknown"):
            with self.subTest(state=state):
                guardian = Guardian.__new__(Guardian)
                guardian.control = mock.Mock()
                guardian.roles = {"registered": True}
                guardian.spec = {"mode": "output-control"}
                guardian.deadline = 100
                guardian.observer = mock.Mock()
                guardian.audit = _Audit()
                guardian.wait_gone = mock.Mock(side_effect=(True, False))
                with self.assertRaisesRegex(CustodyError, "cooperative cleanup survivor"):
                    guardian.cleanup()
                guardian.observer.signal.assert_not_called()
    def test_real_wait_gone_preserves_matching_and_unknown_writer_and_owner(self):
        from d16_runtime.guardian import Guardian

        for role in ("writer", "owner"):
            for observed, expected in (("matching", False), ("unknown", "unknown cleanup identity")):
                with self.subTest(role=role, observed=observed):
                    guardian = Guardian.__new__(Guardian)
                    guardian.deadline = 100
                    guardian.cleanup_deadline = 2
                    guardian.observer = mock.Mock()
                    guardian.observer.observe.return_value = observed
                    guardian.audit = mock.Mock()
                    clock = iter((0, 0, 0, 3))
                    with mock.patch("d16_runtime.guardian.time.monotonic",
                                    side_effect=lambda: next(clock)), \
                         mock.patch("d16_runtime.guardian.time.sleep"):
                        if isinstance(expected, str):
                            with self.assertRaisesRegex(CustodyError, expected):
                                guardian.wait_gone(role, 10)
                        else:
                            self.assertIs(guardian.wait_gone(role, 10), expected)
                    guardian.observer.observe.assert_called_once_with(role)
                    guardian.observer.signal.assert_not_called()
