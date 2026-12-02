"""Fake-channel/watchdog semantics without spawning an agent process."""
import socket
import threading
import time
import unittest
from contextlib import redirect_stdout
from io import StringIO
from unittest import mock

from d16_runtime import fake_agent


class FakeAgentControlTests(unittest.TestCase):
    def test_version_probe_matches_vendor_output_without_socket_or_watchdog(self):
        output = StringIO()
        with mock.patch.object(fake_agent.sys, "argv", ["claude", "--version"]), \
             mock.patch.object(fake_agent.socket, "socket") as socket_create, \
             mock.patch.object(fake_agent.threading, "Thread") as thread_create, \
             redirect_stdout(output):
            fake_agent.main()
        self.assertEqual(output.getvalue(), "2.1.322 (Claude Code)\n")
        socket_create.assert_not_called()
        thread_create.assert_not_called()

    def run_watch(self, deadline):
        local, peer = socket.socketpair()
        gate = threading.Event()
        exited = threading.Event()
        exit_codes = []

        class WatchdogExit(Exception):
            pass

        def stop(code):
            exit_codes.append(code)
            exited.set()
            raise WatchdogExit()

        def run():
            with mock.patch.object(fake_agent.os, "_exit", side_effect=stop):
                try:
                    fake_agent._watch(local, deadline, gate)
                except WatchdogExit:
                    pass

        thread = threading.Thread(target=run)
        thread.start()
        return local, peer, gate, exited, exit_codes, thread

    def test_control_eof_exits_independently_and_does_not_release_gate(self):
        local, peer, gate, exited, codes, thread = self.run_watch(time.monotonic() + 5)
        peer.close()
        self.assertTrue(exited.wait(1))
        thread.join(1)
        local.close()
        self.assertEqual(codes, [74])
        self.assertFalse(gate.is_set())

    def test_watchdog_deadline_exits_even_without_a_gate_release(self):
        local, peer, gate, exited, codes, thread = self.run_watch(time.monotonic() - 1)
        self.assertTrue(exited.wait(1))
        thread.join(1)
        local.close()
        peer.close()
        self.assertEqual(codes, [75])
        self.assertFalse(gate.is_set())

    def test_release_is_single_use_and_only_opens_the_fake_gate(self):
        local, peer, gate, exited, codes, thread = self.run_watch(time.monotonic() + 5)
        peer.sendall(b"release\n")
        self.assertTrue(gate.wait(1))
        peer.sendall(b"release\n")
        self.assertTrue(exited.wait(1))
        thread.join(1)
        local.close()
        peer.close()
        self.assertEqual(codes, [74])


if __name__ == "__main__":
    unittest.main()
