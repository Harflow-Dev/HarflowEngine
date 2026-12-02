"""Injected role, census, custody, and CLI checks; never starts children."""
import builtins
import contextlib
import hashlib
import io
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

from d16_runtime import recovery, recovery_custody, recovery_host
from d16_runtime.policy import CustodyError, Identity


BOOT = "12345678-1234-4234-8234-123456789abc"


def identity(pid, seconds=100):
    return Identity(pid, seconds, 7, BOOT)


def sample(pid, parent, leader, path=recovery_host.EXECUTABLE, seconds=100):
    return {"identity": identity(pid, seconds), "ppid": parent, "pgid": leader,
            "session": leader, "zombie": False, "path": path}


class RecoveryHostTests(unittest.TestCase):
    def roles(self):
        owner = 801
        return {
            "owner": sample(owner, 1, owner),
            "writer": sample(802, owner, owner),
            "fake": sample(803, owner, owner),
        }

    def setup_enroll(self, roles=None):
        roles = roles or self.roles()
        owner_pid = roles["owner"]["identity"].pid
        nonce, case, deadline = "a" * 32, "A", 100.0
        ready = {"nonce": nonce, "event": "ready", "role": "owner",
                 "pid": owner_pid,
                 "children": {role: roles[role]["identity"].pid
                              for role in ("writer", "fake")}}
        owner = mock.Mock()
        owner.child.pid = owner_pid
        owner.argv = recovery_host.actor_argv(
            recovery_host.STUB, nonce, case, "owner", deadline - 2)
        observer = mock.Mock()
        observer.sample.side_effect = lambda pid: roles[pid_to_role(roles, pid)]
        observer.register.return_value = "registered"
        observer.seal.return_value = "sealed"
        expected = {
            owner_pid: [recovery_host.EXECUTABLE, *owner.argv[1:]],
            roles["writer"]["identity"].pid: recovery_host.actor_argv(
                recovery_host.EXECUTABLE, nonce, case, "writer", deadline - 4),
            roles["fake"]["identity"].pid: recovery_host.actor_argv(
                recovery_host.EXECUTABLE, nonce, case, "fake", deadline - 4),
        }
        commands = []

        class CommandFactory:
            def __init__(self, argv, _env, **_options):
                commands.append(argv)
                self.argv = argv

            def wait(self):
                pid = int(self.argv[-1])
                return 0, (" ".join(expected[pid]) + "\n").encode(), b""

        return observer, owner, ready, case, nonce, deadline, CommandFactory, commands

    def test_enroll_accepts_only_final_executable_with_bookended_exact_argv(self):
        args = self.setup_enroll()
        observer, owner, ready, case, nonce, deadline, factory, commands = args
        roles = recovery_host.enroll(observer, owner, ready, case, nonce, deadline, factory)
        self.assertEqual(set(roles), {"owner", "writer", "fake"})
        self.assertEqual(len(commands), 3)
        self.assertEqual([call.args[0] for call in observer.register.call_args_list],
                         ["owner", "writer", "fake"])
        observer.seal.assert_called_once_with()
        # Actual registration.argv samples each original PID on both sides of ps.
        self.assertGreaterEqual(observer.sample.call_count, 12)

    def test_enroll_rejects_stub_as_observed_kernel_executable(self):
        roles = self.roles()
        roles["writer"] = sample(802, 801, 801, path=recovery_host.STUB)
        args = self.setup_enroll(roles)
        observer, owner, ready, case, nonce, deadline, factory, commands = args
        with self.assertRaisesRegex(CustodyError, "topology/executable differs"):
            recovery_host.enroll(observer, owner, ready, case, nonce, deadline, factory)
        self.assertEqual(len(commands), 1)  # Owner argv is checked before peer topology.
        observer.register.assert_not_called()
        observer.seal.assert_not_called()

    def test_enroll_rejects_identity_change_between_argv_bookends(self):
        args = self.setup_enroll()
        observer, owner, ready, case, nonce, deadline, factory, commands = args
        original_sample = observer.sample.side_effect
        counts = {}

        def changed_on_second_writer_sample(pid):
            role = pid_to_role(self.roles(), pid)
            counts[pid] = counts.get(pid, 0) + 1
            value = original_sample(pid)
            if role == "writer" and counts[pid] == 3:
                return sample(pid, 801, 801, seconds=101)
            return value

        observer.sample.side_effect = changed_on_second_writer_sample
        with self.assertRaisesRegex(CustodyError, "argv or identity bookends differ"):
            recovery_host.enroll(observer, owner, ready, case, nonce, deadline, factory)
        self.assertEqual(len(commands), 2)
        observer.register.assert_not_called()
        observer.seal.assert_not_called()

    def test_final_census_rejects_any_associated_extra_candidate(self):
        roles = self.roles()
        observer = mock.Mock()
        observer.observe.return_value = "dead"
        own = sample(900, 1, 900)
        observer.sample.return_value = own
        leader = roles["owner"]["identity"].pid
        associated = {999: (leader, 999, "/scratch/unexplained")}
        audit = mock.Mock()
        with mock.patch.object(recovery_host.os, "getpid", return_value=900), \
             mock.patch.object(recovery_host, "table", return_value=associated) as table:
            with self.assertRaisesRegex(CustodyError, "associated census not clear"):
                recovery_host.final_census(observer, roles, 100.0, audit)
        table.assert_called_once_with(100.0, None)
        self.assertEqual(observer.observe.call_count, 3)
        audit.write.assert_any_call("final-observation", role="owner", value="dead")
        self.assertFalse(any(call.args[0] == "final-census"
                             for call in audit.write.call_args_list))

    def test_negative_probe_census_requires_c_extra_and_absent_d_owner(self):
        roles = self.roles()
        leader = roles["owner"]["identity"].pid
        extra = sample(804, leader, leader)
        roles["extra"] = extra
        observer = mock.Mock()
        observer.sample.side_effect = lambda pid: next(
            value for value in roles.values() if value["identity"].pid == pid)
        rows = {leader: (1, leader, recovery_host.EXECUTABLE),
                extra["identity"].pid: (leader, leader, recovery_host.EXECUTABLE)}
        audit = mock.Mock()
        with mock.patch.object(recovery_host, "table", return_value=rows) as table:
            recovery_host.census(observer, roles, "owner", 100.0, audit)
            table.assert_called_once_with(100.0, None)
        scoped = audit.write.call_args.kwargs["scoped_rows"]
        self.assertEqual(set(scoped), {leader, extra["identity"].pid})

        observer.reset_mock()
        writer = roles["writer"]
        observer.sample.side_effect = lambda pid: next(
            value for value in roles.values() if value["identity"].pid == pid)
        rows_with_owner = dict(rows)
        with mock.patch.object(recovery_host, "table", return_value=rows_with_owner):
            with self.assertRaisesRegex(CustodyError, "original owner remains"):
                recovery_host.census(observer, roles, "writer", 100.0, audit)
        self.assertEqual(observer.sample.call_args_list,
                         [mock.call(writer["identity"].pid),
                          mock.call(writer["identity"].pid)])

    def test_inert_cli_validation_hashes_exact_selected_bytes_without_actor_import(self):
        selected = b'{ "exact": "input bytes" }\n'
        packet = {"cases": ["A", "B", "C", "D"]}
        output = io.StringIO()
        imports = []
        original_import = builtins.__import__

        def track_import(name, globals=None, locals=None, fromlist=(), level=0):
            imports.append((name, level))
            return original_import(name, globals, locals, fromlist, level)

        with mock.patch.object(recovery, "load_packet", return_value=(packet, selected)) as load, \
             mock.patch.object(recovery, "reserve_case") as reserve, \
             mock.patch.object(sys, "argv", ["recovery", "/scratch/packet.json"]), \
             mock.patch("builtins.__import__", side_effect=track_import), \
             contextlib.redirect_stdout(output):
            self.assertEqual(recovery.main(), 0)
        load.assert_called_once_with("/scratch/packet.json", None, return_bytes=True)
        reserve.assert_not_called()
        self.assertNotIn(("recovery_host", 1), imports)
        self.assertEqual(output.getvalue(),
                         '{"validated": true, "executed": false, "packet_sha256": "' +
                         hashlib.sha256(selected).hexdigest() + '"}\n')

    def test_execute_cli_archives_exact_selected_bytes_before_mocked_cases(self):
        selected = b'{ "packet": [1,2,3] }\n'
        digest = hashlib.sha256(selected).hexdigest()
        packet = {"cases": ["A", "B", "C", "D"]}
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            with mock.patch.object(recovery, "load_packet", return_value=(packet, selected)), \
                 mock.patch.object(recovery, "reserve_case", return_value=base), \
                 mock.patch.object(sys, "argv", ["recovery", "/scratch/p.json",
                                                   "--execute-sha256", digest]), \
                 mock.patch("d16_runtime.recovery_host.run_case") as run_case:
                self.assertEqual(recovery.main(), 0)
            self.assertEqual((base / "selected-packet.json").read_bytes(), selected)
            self.assertEqual((base / "execute-selector.txt").read_text(), digest + "\n")
            self.assertEqual([call.args[2] for call in run_case.call_args_list],
                             ["A", "B", "C", "D"])

    def test_finalization_attempts_all_owned_waits_after_journal_failure(self):
        owner, observer, metadata = mock.Mock(), mock.Mock(), mock.Mock()
        owner.child.pid = 701
        owner.child.stdin.closed = False
        owner.wait.return_value = 0
        observer.child.pid = 702
        observer.child.stdin.closed = False
        observer.close.return_value = 0
        metadata.settle.return_value = None
        audit = mock.Mock()
        audit.write.side_effect = OSError("journal unavailable")
        with self.assertRaisesRegex(CustodyError, "signal-free final custody unresolved"):
            recovery_custody.close_owned(owner, observer, metadata, audit, 100.0)
        owner.child.stdin.close.assert_called_once_with()
        owner.wait.assert_called_once_with(100.0)
        metadata.settle.assert_called_once_with()
        observer.close.assert_called_once()
        owner.child.terminate.assert_not_called()
        owner.child.kill.assert_not_called()

    def test_metadata_settle_waits_every_retained_handle_after_one_failure(self):
        audit = mock.Mock()
        metadata = recovery_custody.Metadata(audit)
        unresolved, completed = mock.Mock(), mock.Mock()
        unresolved.child.pid, completed.child.pid = 710, 711
        unresolved.wait.side_effect = CustodyError("wait deadline")
        completed.wait.return_value = (0, b"ok", b"")
        metadata.children = [unresolved, completed]
        with self.assertRaisesRegex(CustodyError, "metadata custody unresolved"):
            metadata.settle()
        unresolved.wait.assert_called_once_with()
        completed.wait.assert_called_once_with()
        self.assertFalse(any("terminate" in call.args or "kill" in call.args
                             for call in audit.write.call_args_list))


def pid_to_role(roles, pid):
    return next(role for role, value in roles.items()
                if value["identity"].pid == pid)


if __name__ == "__main__":
    unittest.main()
