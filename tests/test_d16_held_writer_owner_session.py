"""Mock-only tests for owner, inner, and guardian session gates."""

import errno
import stat
import unittest
from dataclasses import replace
from types import SimpleNamespace

from d16_runtime.held_writer_lane import FileIdentity, LaneBinding
from d16_runtime.held_writer_owner_session import (
    FileEvidence, GuardianInput, GuardianPorts, InnerInput, KernelIdentity, KernelRecord,
    LockEvidence, OwnerSample, Refusal, SessionPorts, Terminal,
    guardian_gate, inner_gate, lane_process_identity, outer_sample)


BOOT = "12345678-1234-1234-1234-123456789abc"


def identity(pid, parent, *, seconds=None, micros=17, boot=BOOT):
    return KernelIdentity(pid, parent, 503, pid + 1000 if seconds is None else seconds,
                          micros, boot)


class PortHarness:
    def __init__(self, *, pid=100, parent=1, group=20, session=30,
                 boot=BOOT, fd0_device=55, records=None):
        self.values = dict(pid=pid, ppid=parent, uid=503, euid=503,
            group=group, session=session, boot=boot, fd0_device=fd0_device)
        self.calls = []
        self.is_tty = {0: True, 9: True}
        self.foreground_groups = {0: group, 9: group}
        self.open_fd = 9
        self.close_error = None
        self.fstats = {}
        self.records = {} if records is None else dict(records)
        self.lock_evidence = None
        self.overrides = {}

    def _call(self, name, default, *args):
        self.calls.append((name, *args))
        callback = self.overrides.get(name)
        return callback(*args) if callback is not None else default

    def ports(self):
        def fstat(fd):
            self.calls.append(("fstat", fd))
            callback = self.overrides.get("fstat")
            if callback is not None: return callback(fd)
            return self.fstats[fd]
        def isatty(fd): return self._call("isatty", self.is_tty.get(fd, False), fd)
        def foreground(fd): return self._call("foreground", self.foreground_groups.get(fd, -1), fd)
        def open_tty(): return self._call("open_tty", self.open_fd)
        def close_tty(fd):
            self.calls.append(("close_tty", fd))
            if self.close_error is not None: raise self.close_error
        def one(name): return lambda: self._call(name, self.values[name])
        def kernel(pid):
            self.calls.append(("kernel", pid))
            callback = self.overrides.get("kernel")
            return callback(pid) if callback else self.records[pid]
        def reopened_lock(expected):
            self.calls.append(("reopened_lock", expected))
            callback = self.overrides.get("reopened_lock")
            return callback(expected) if callback else self.lock_evidence
        return SessionPorts(fstat=fstat,
            tty_device=lambda: self._call("tty_device", self.values["fd0_device"]),
            isatty=isatty, foreground=foreground, open_tty=open_tty,
            close_tty=close_tty, pid=one("pid"), ppid=one("ppid"),
            uid=one("uid"), euid=one("euid"), group=one("group"),
            session=one("session"), boot=one("boot"), kernel=kernel,
            reopened_lock=reopened_lock)

    def guardian_ports(self):
        def fstat(fd):
            self.calls.append(("fstat", fd))
            callback = self.overrides.get("fstat")
            if callback is not None: return callback(fd)
            return self.fstats[fd]
        def one(name): return lambda: self._call(name, self.values[name])
        def kernel(pid):
            self.calls.append(("kernel", pid))
            callback = self.overrides.get("kernel")
            return callback(pid) if callback else self.records[pid]
        return GuardianPorts(fstat=fstat, pid=one("pid"), ppid=one("ppid"),
            uid=one("uid"), euid=one("euid"), group=one("group"),
            session=one("session"), boot=one("boot"), kernel=kernel)


def owner_fixture():
    caller = identity(100, 1)
    h = PortHarness(records={100: KernelRecord(caller, 2)})
    return h, caller


def inner_fixture():
    caller = identity(100, 1)
    child = identity(200, 100)
    h = PortHarness(pid=200, parent=100, group=20, session=30,
        records={200: KernelRecord(child, 4), 100: KernelRecord(caller, 1)})
    terminal = Terminal(55, 20, 30)
    outer = OwnerSample(terminal, caller)
    label = "Harflow-UID503"
    holder_bytes = f"{label} 2026-12-04T02:03:04Z pid=100\n".encode()
    lock_id, holder_id = FileIdentity(7, 81), FileIdentity(7, 82)
    packet_sha256, nonce = "a"*64, "b"*32
    lane = LaneBinding(packet_sha256, nonce, lane_process_identity(caller),
        lock_id, holder_id, holder_bytes)
    expected = InnerInput(outer, BOOT, lane, label, 0o700, 0o600,
                          packet_sha256, nonce)
    h.lock_evidence = LockEvidence(
        FileEvidence(7, 81, stat.S_IFDIR | 0o700, 503, 2),
        FileEvidence(7, 82, stat.S_IFREG | 0o600, 503, 1),
        holder_bytes, True)
    return h, outer, expected, caller, child


class OwnerSessionTests(unittest.TestCase):
    def test_outer_uses_fd0_terminal_device_and_accepts_only_foreground_owner(self):
        h, caller = owner_fixture()
        h.fstats[0] = FileEvidence(999, 1, stat.S_IFCHR | 0o600, 503, 1)
        result = outer_sample(h.ports(), BOOT)
        self.assertTrue(result.accepted, result.error)
        self.assertEqual(result.value, OwnerSample(Terminal(55, 20, 30), caller))
        self.assertNotIn(("fstat", 0), h.calls)
        self.assertIn(("tty_device",), h.calls)
        self.assertIn(("close_tty", 9), h.calls)

        for failure, setup in (
            ("fd0_not_tty", lambda value: value.is_tty.update({0: False})),
            ("fd0_not_foreground", lambda value: value.foreground_groups.update({0: 21})),
        ):
            with self.subTest(failure=failure):
                h, _ = owner_fixture(); setup(h)
                refused = outer_sample(h.ports(), BOOT)
                self.assertFalse(refused.accepted)
                self.assertIsInstance(refused.error, Refusal)
                self.assertIn(failure, str(refused.error))
                self.assertNotIn(("close_tty", 9), h.calls)

    def test_outer_foreground_without_controlling_tty_and_enxio_open_keep_original_refusal(self):
        for stage in ("foreground", "open_tty"):
            with self.subTest(stage=stage):
                h, _ = owner_fixture()
                original = OSError(errno.ENOTTY if stage == "foreground" else errno.ENXIO,
                                   "no controlling terminal")
                if stage == "foreground":
                    h.overrides["foreground"] = lambda fd: (_ for _ in ()).throw(original)
                else:
                    h.overrides["open_tty"] = lambda: (_ for _ in ()).throw(original)
                result = outer_sample(h.ports(), BOOT)
                self.assertFalse(result.accepted)
                self.assertIs(result.error, original)
                self.assertIsNone(result.close_error)
                self.assertIsNone(result.value)
                self.assertNotIn(("close_tty", 9), h.calls)
                self.assertFalse(any(call[0] == "kernel" for call in h.calls))

    def test_inner_repeats_foreground_checks_and_binds_same_terminal_with_valid_parent(self):
        h, outer, expected, caller, child = inner_fixture()
        result = inner_gate(h.ports(), expected)
        self.assertTrue(result.accepted, result.error)
        self.assertEqual(result.value.owner.terminal, outer.terminal)
        self.assertEqual(result.value.owner.identity, child)
        self.assertEqual(result.value.parent, caller)
        self.assertEqual([call[1] for call in h.calls if call[0] == "foreground"], [0, 9])
        self.assertEqual([call[1] for call in h.calls if call[0] == "isatty"], [0, 9])
        self.assertEqual([call[0] for call in h.calls].count("reopened_lock"), 1)

        # The same process, parent, groups and valid holder cannot substitute fd0.
        h, outer, expected, _, _ = inner_fixture()
        h.values["fd0_device"] = 56
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("terminal_binding_changed", str(refused.error))

        h, _, expected, _, _ = inner_fixture()
        h.foreground_groups[0] = 21
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("fd0_not_foreground", str(refused.error))

        h, _, expected, _, _ = inner_fixture()
        h.values["session"] = 31
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("terminal_binding_changed", str(refused.error))

    def test_inner_requires_registered_boot_exact_parent_birth_and_eligible_live_status(self):
        h, _outer, expected, _caller, child = inner_fixture()
        for status in (1, 2, 3, 4):
            with self.subTest(status=status):
                h, _outer, expected, _caller, child = inner_fixture()
                h.records[200] = KernelRecord(child, status)
                self.assertTrue(inner_gate(h.ports(), expected).accepted)

        h, _outer, expected, _caller, child = inner_fixture()
        h.values["boot"] = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("registered_boot", str(refused.error))

        h, _outer, expected, _caller, child = inner_fixture()
        h.records[100] = KernelRecord(identity(100, 1, seconds=999), 2)
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("original_parent_changed", str(refused.error))

        h, _outer, expected, _caller, child = inner_fixture()
        h.values["ppid"] = 1
        h.records[200] = KernelRecord(identity(200, 1), 2)
        h.records[1] = KernelRecord(KernelIdentity(1, 1, 0, 1, 0, BOOT), 1)
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("kernel_identity_or_status", str(refused.error))

        h, _outer, expected, _caller, child = inner_fixture()
        h.records[200] = KernelRecord(child, 5)
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("kernel_identity_or_status", str(refused.error))

    def test_lane_parent_serializer_and_holder_bytes_are_bound_to_same_inode_and_parent(self):
        h, _outer, expected, caller, _child = inner_fixture()
        self.assertEqual(expected.lane.wrapper, lane_process_identity(caller))
        self.assertEqual(expected.lane.wrapper.start, "1100.000017")
        self.assertTrue(inner_gate(h.ports(), expected).accepted)

        # Same descriptor-bound text with a substituted holder inode is refused.
        h, _outer, expected, _caller, _child = inner_fixture()
        good = h.lock_evidence
        h.lock_evidence = LockEvidence(good.lock,
            FileEvidence(good.holder.device, good.holder.inode+1, good.holder.mode,
                         good.holder.uid, good.holder.links), good.holder_bytes, True)
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("reopened_lock_binding", str(refused.error))

        for field in ("packet_sha256", "nonce"):
            with self.subTest(field=field):
                h, _outer, expected, _caller, _child = inner_fixture()
                replacement = "c"*64 if field == "packet_sha256" else "c"*32
                changed = InnerInput(expected.outer, expected.registered_boot,
                    expected.lane, expected.label, expected.lock_mode,
                    expected.holder_mode,
                    replacement if field == "packet_sha256" else expected.packet_sha256,
                    replacement if field == "nonce" else expected.nonce)
                refused = inner_gate(h.ports(), changed)
                self.assertFalse(refused.accepted)
                self.assertIn("wrapper_envelope_parent", str(refused.error))
                self.assertNotIn("reopened_lock", [row[0] for row in h.calls])

        for field, replacement in (("packet_sha256", "not-a-digest"),
                                   ("nonce", "not-a-nonce"),
                                   ("label", "invalid label")):
            with self.subTest(malformed=field):
                h, _outer, expected, _caller, _child = inner_fixture()
                invalid = replace(expected, **{field: replacement})
                refused = inner_gate(h.ports(), invalid)
                self.assertFalse(refused.accepted)
                self.assertNotIn("reopened_lock", [row[0] for row in h.calls])

        h, _outer, expected, _caller, _child = inner_fixture()
        wrong_parent = identity(100, 1, seconds=1099, micros=17)
        lane = LaneBinding(expected.lane.packet, expected.lane.nonce,
            lane_process_identity(wrong_parent), expected.lane.lock,
            expected.lane.holder, expected.lane.holder_bytes)
        refused = inner_gate(h.ports(), InnerInput(expected.outer, BOOT, lane,
            expected.label, expected.lock_mode, expected.holder_mode,
            expected.packet_sha256, expected.nonce))
        self.assertFalse(refused.accepted)
        self.assertIn("wrapper_envelope_parent", str(refused.error))
        self.assertNotIn("reopened_lock", [row[0] for row in h.calls])

        h, _outer, expected, _caller, _child = inner_fixture()
        label = "L" * 80
        holder_bytes = f"{label} 2026-12-04T02:03:04Z pid=100\n".encode()
        lane = replace(expected.lane, holder_bytes=holder_bytes)
        h.lock_evidence = replace(h.lock_evidence, holder_bytes=holder_bytes)
        at_limit = replace(expected, lane=lane, label=label)
        self.assertTrue(inner_gate(h.ports(), at_limit).accepted)
        h.calls.clear()
        over_limit = replace(at_limit, label=label + "x")
        refused = inner_gate(h.ports(), over_limit)
        self.assertFalse(refused.accepted)
        self.assertIn("holder_label", str(refused.error))
        self.assertNotIn("reopened_lock", [row[0] for row in h.calls])

        h, _outer, expected, _caller, _child = inner_fixture()
        good = h.lock_evidence
        h.lock_evidence = LockEvidence(good.lock, good.holder, b"different holder bytes\n", True)
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("reopened_lock_binding", str(refused.error))

    def test_terminal_transitions_and_boot_parent_bookends_fail_closed(self):
        h, _outer, expected, _caller, _child = inner_fixture()
        group_values = iter((20, 21))
        h.overrides["group"] = lambda: next(group_values)
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("terminal_sample_shape_or_transition", str(refused.error))

        h, _outer, expected, _caller, _child = inner_fixture()
        boot_values = iter((BOOT, BOOT, BOOT, "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"))
        h.overrides["boot"] = lambda: next(boot_values)
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("parent_or_boot_transition", str(refused.error))

        h, _outer, expected, _caller, _child = inner_fixture()
        parent_values = iter((100, 100, 1))
        h.overrides["ppid"] = lambda: next(parent_values)
        refused = inner_gate(h.ports(), expected)
        self.assertFalse(refused.accepted)
        self.assertIn("parent_or_boot_transition", str(refused.error))

    def test_guardian_uses_fifo_identity_and_inherited_group_without_terminal_calls(self):
        parent = identity(200, 100)
        own = identity(300, 200)
        h = PortHarness(pid=300, parent=200, group=20, session=30,
            records={300: KernelRecord(own, 2), 200: KernelRecord(parent, 1)})
        fifo = [FileEvidence(1, ino, stat.S_IFIFO | 0o600, 503, 1)
                for ino in (41, 42, 43)]
        for fd, item in enumerate(fifo): h.fstats[fd] = item
        result = guardian_gate(h.guardian_ports(), GuardianInput(parent, BOOT, 20, 30))
        self.assertTrue(result.accepted, result.error)
        self.assertEqual(result.value.pipes, tuple(fifo))
        self.assertNotIn("isatty", GuardianPorts.__dataclass_fields__)
        self.assertNotIn("foreground", GuardianPorts.__dataclass_fields__)
        self.assertNotIn("open_tty", GuardianPorts.__dataclass_fields__)

        h.fstats[2] = fifo[1]
        refused = guardian_gate(h.guardian_ports(), GuardianInput(parent, BOOT, 20, 30))
        self.assertFalse(refused.accepted)
        self.assertIn("guardian_original_pipes", str(refused.error))

        h = PortHarness(pid=300, parent=200, group=20, session=30,
            records={300: KernelRecord(own, 2), 200: KernelRecord(parent, 1)})
        h.fstats[0] = FileEvidence(1, 40, stat.S_IFCHR | 0o600, 503, 1)
        h.fstats[1], h.fstats[2] = fifo[1], fifo[2]
        refused = guardian_gate(h.guardian_ports(), GuardianInput(parent, BOOT, 20, 30))
        self.assertFalse(refused.accepted)
        self.assertIn("guardian_original_pipes", str(refused.error))

        h = PortHarness(pid=300, parent=200, group=20, session=30,
            records={300: KernelRecord(own, 2), 200: KernelRecord(parent, 1)})
        for fd, item in enumerate(fifo): h.fstats[fd] = item
        calls = {"count": 0}
        def changed_file_identity(fd):
            calls["count"] += 1
            original = h.fstats[fd]
            if calls["count"] > 3 and fd == 1:
                return FileEvidence(original.device, original.inode+100,
                    original.mode, original.uid, original.links)
            return original
        h.overrides["fstat"] = changed_file_identity
        refused = guardian_gate(h.guardian_ports(), GuardianInput(parent, BOOT, 20, 30))
        self.assertFalse(refused.accepted)
        self.assertIn("guardian_startup_transition", str(refused.error))

    def test_guardian_session_parent_boot_and_pipe_bookends_are_rechecked(self):
        parent = identity(200, 100); own = identity(300, 200)
        def fixture():
            h = PortHarness(pid=300, parent=200, group=20, session=30,
                records={300: KernelRecord(own, 2), 200: KernelRecord(parent, 1)})
            for fd, ino in enumerate((41, 42, 43)):
                h.fstats[fd] = FileEvidence(1, ino, stat.S_IFIFO | 0o600, 503, 1)
            return h

        h = fixture(); group_values = iter((20, 21))
        h.overrides["group"] = lambda: next(group_values)
        refused = guardian_gate(h.guardian_ports(), GuardianInput(parent, BOOT, 20, 30))
        self.assertFalse(refused.accepted)
        self.assertIn("guardian_startup_transition", str(refused.error))

        h = fixture(); session_values = iter((30, 31))
        h.overrides["session"] = lambda: next(session_values)
        refused = guardian_gate(h.guardian_ports(), GuardianInput(parent, BOOT, 20, 30))
        self.assertFalse(refused.accepted)
        self.assertIn("guardian_startup_transition", str(refused.error))

        h = fixture(); ppid_values = iter((200, 201))
        h.overrides["ppid"] = lambda: next(ppid_values)
        refused = guardian_gate(h.guardian_ports(), GuardianInput(parent, BOOT, 20, 30))
        self.assertFalse(refused.accepted)
        self.assertIn("guardian_original_supervisor", str(refused.error))

        h = fixture(); boot_values = iter((BOOT, BOOT, "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"))
        h.overrides["boot"] = lambda: next(boot_values)
        refused = guardian_gate(h.guardian_ports(), GuardianInput(parent, BOOT, 20, 30))
        self.assertFalse(refused.accepted)
        self.assertIn("guardian_startup_transition", str(refused.error))

    def test_first_terminal_error_and_close_failure_are_retained_separately(self):
        h, _ = owner_fixture()
        first = KeyboardInterrupt("TTY query interrupted")
        close = RuntimeError("close observation failed")
        def isatty(fd):
            if fd == 0: return True
            raise first
        h.overrides["isatty"] = isatty
        h.close_error = close
        result = outer_sample(h.ports(), BOOT)
        self.assertIs(result.error, first)
        self.assertIs(result.close_error, close)
        self.assertIsNone(result.value)
        self.assertEqual([row for row in h.calls if row[0] == "close_tty"],
                         [("close_tty", 9)])

        h, _ = owner_fixture()
        first = Refusal("injected foreground failure")
        def foreground(fd):
            if fd == 9: raise first
            return 20
        h.overrides["foreground"] = foreground
        h.close_error = close
        result = outer_sample(h.ports(), BOOT)
        self.assertIs(result.error, first)
        self.assertIs(result.close_error, close)

    def test_lock_read_error_and_interruption_are_preserved_after_terminal_close(self):
        errors = (OSError("lock read failed"), KeyboardInterrupt("lock read interrupted"))
        for original in errors:
            with self.subTest(error=type(original).__name__):
                h, _outer, expected, _caller, _child = inner_fixture()
                calls = []
                def read_lock(value):
                    calls.append(value)
                    raise original
                h.overrides["reopened_lock"] = read_lock
                result = inner_gate(h.ports(), expected)
                self.assertIs(result.error, original)
                self.assertIsNone(result.close_error)
                self.assertIsNone(result.value)
                self.assertEqual(len(calls), 1)
                self.assertEqual([row for row in h.calls if row[0] == "close_tty"],
                                 [("close_tty", 9)])

    def test_close_failure_after_valid_terminal_sample_blocks_operation(self):
        h, _ = owner_fixture()
        failure = OSError("controlling tty close failed")
        h.close_error = failure
        result = outer_sample(h.ports(), BOOT)
        self.assertFalse(result.accepted)
        self.assertIsNone(result.error)
        self.assertIs(result.close_error, failure)
        self.assertIsNone(result.value)
        self.assertNotIn(("kernel", 100), h.calls)
        self.assertEqual([row for row in h.calls if row[0] == "close_tty"],
                         [("close_tty", 9)])


if __name__ == "__main__":
    unittest.main()
