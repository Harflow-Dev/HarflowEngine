"""Mock-only descriptor-relative lane port tests; no host filesystem effects."""

import errno
import json
import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_lane import (
    BoundLock, ClaimState, Disposition, FileIdentity, LaneBinding,
    OriginalWait, ProcessIdentity, ReleaseProof, WrapperAudit,
)
from d16_runtime.held_writer_native_lane import (
    LOCK_NAME, HOLDER_NAME, NativeLanePorts, NodeStat, ParentBinding,
    RemovalUncertain, RetainedError,
)


BOOT = "12345678-1234-4234-8234-123456789abc"
PACKET = "a" * 64
NONCE = "0123456789abcdef0123456789abcdef"
LABEL = "D16-test"
TIME = "2026-12-04T12:00:00Z"


class FakeFS:
    def __init__(self, *, fail=None, mkdir_errno=None, holder_short_write=None,
                 audit_short_write=None,
                 replace_lock=False, holder_changed=False, late_entry=False,
                 lock_open_wrong=False, parent_sync_fail=False,
                 interrupt_at=None, after_rmdir="absent", post_unlink_nlink=0,
                 post_unlink_identity=None, post_rmdir_nlink=0,
                 post_rmdir_identity=None, pre_first_stat_replaced=False):
        self.events = []
        self.fail = fail
        self.mkdir_errno = mkdir_errno
        self.holder_short_write = holder_short_write
        self.audit_short_write = audit_short_write
        self.replace_lock = replace_lock
        self.holder_changed = holder_changed
        self.late_entry = late_entry
        self.lock_open_wrong = lock_open_wrong
        self.parent_sync_fail = parent_sync_fail
        self.interrupt_at = interrupt_at
        self.after_rmdir = after_rmdir
        self.post_unlink_nlink = post_unlink_nlink
        self.post_unlink_identity = post_unlink_identity
        self.post_rmdir_nlink = post_rmdir_nlink
        self.post_rmdir_identity = post_rmdir_identity
        self.pre_first_stat_replaced = pre_first_stat_replaced
        self.workspace = object()
        self.private = object()
        self.lock_handle = object()
        self.holder_handle = object()
        self.audit_handle = object()
        self.workspace_stat = NodeStat(FileIdentity(1, 10), 503, 0o755, "directory", 5)
        self.private_stat = NodeStat(FileIdentity(1, 11), 503, 0o700, "directory", 2)
        self.lock_stat = NodeStat(FileIdentity(1, 20), 503, 0o755, "directory", 2)
        self.holder_stat = NodeStat(FileIdentity(1, 21), 503, 0o644, "regular", 1)
        self.audit_stat = NodeStat(FileIdentity(1, 22), 503, 0o600, "regular", 1)
        self.removed_lock_stat = None
        self.holder_data = None
        self.audit_data = None
        self.holder_exists = False
        self.audit_exists = False
        self.directory_exists = False

    def _event(self, name, *args):
        self.events.append((name, *args))
        if self.interrupt_at == name:
            raise KeyboardInterrupt("injected " + name)
        if self.fail == name:
            raise OSError(errno.EIO, "injected " + name)

    def fstat(self, handle):
        name = "fstat_workspace" if handle is self.workspace else (
            "fstat_private" if handle is self.private else (
                "fstat_lock" if handle is self.lock_handle else (
                    "fstat_holder" if handle is self.holder_handle else "fstat_audit")))
        self._event(name)
        if handle is self.workspace: return self.workspace_stat
        if handle is self.private: return self.private_stat
        if handle is self.lock_handle:
            return self.removed_lock_stat if self.removed_lock_stat is not None else self.lock_stat
        if handle is self.holder_handle:
            if self.holder_changed:
                return NodeStat(FileIdentity(1, 999), 503, 0o644, "regular", 1)
            links = self.post_unlink_nlink if not self.holder_exists else self.holder_stat.nlink
            identity = (self.post_unlink_identity if not self.holder_exists
                        and self.post_unlink_identity is not None
                        else self.holder_stat.identity)
            return NodeStat(identity, self.holder_stat.uid,
                            self.holder_stat.mode, self.holder_stat.kind, links)
        return self.audit_stat

    def mkdir(self, parent, name, mode):
        self._event("mkdir", name, mode)
        if self.mkdir_errno is not None:
            raise OSError(self.mkdir_errno, "injected mkdir")
        self.directory_exists = True
        if self.pre_first_stat_replaced:
            self.lock_stat = NodeStat(FileIdentity(1, 98), 503, 0o755, "directory", 2)

    def stat(self, parent, name, *, nofollow):
        self._event("stat", name, nofollow)
        if parent is self.workspace and name == LOCK_NAME:
            if not self.directory_exists:
                if self.after_rmdir == "absent": raise FileNotFoundError(errno.ENOENT, name)
                if self.after_rmdir == "original":
                    return self.removed_lock_stat
                if self.after_rmdir == "replaced":
                    return NodeStat(FileIdentity(1, 99), 503, 0o755, "directory", 2)
                raise OSError(errno.EIO, "ambiguous post-rmdir name")
            if self.replace_lock:
                return NodeStat(FileIdentity(1, 99), 503, 0o755, "directory", 2)
            return self.lock_stat
        if parent is self.lock_handle and name == HOLDER_NAME:
            if not self.holder_exists: raise FileNotFoundError(name)
            return self.holder_stat
        if parent is self.private and name.startswith("held-writer-lane-"):
            if not self.audit_exists: raise FileNotFoundError(name)
            return self.audit_stat
        raise FileNotFoundError(name)

    def open(self, parent, name, *, kind, nofollow, cloexec, exclusive, mode):
        self._event("open", name, kind, nofollow, cloexec, exclusive, mode)
        if kind == "directory":
            if self.lock_open_wrong: return object()
            return self.lock_handle
        if kind == "regular" and name == HOLDER_NAME:
            self.holder_exists = True
            return self.holder_handle
        if kind == "regular" and name.startswith("held-writer-lane-"):
            if self.audit_exists: raise FileExistsError(name)
            self.audit_exists = True
            return self.audit_handle
        raise AssertionError((parent, name, kind))

    def write(self, handle, data):
        self._event("write_holder" if handle is self.holder_handle else "write_audit", handle, data)
        configured = (self.holder_short_write if handle is self.holder_handle
                      else self.audit_short_write)
        limit = configured if configured is not None else len(data)
        value = data[:limit]
        if handle is self.holder_handle: self.holder_data = value
        else: self.audit_data = value
        return len(value)

    def read(self, handle, limit):
        self._event("read_holder" if handle is self.holder_handle else "read_audit", handle, limit)
        value = self.holder_data if handle is self.holder_handle else self.audit_data
        return value or b""

    def listdir(self, handle):
        self._event("listdir", "lock")
        entries = [HOLDER_NAME] if self.holder_exists else []
        if self.late_entry:
            entries.append("late-entry")
        return tuple(entries)

    def fsync(self, handle):
        name = "fsync_private" if handle is self.private else "fsync_audit"
        self._event(name, handle)
        if self.parent_sync_fail and handle is self.private:
            raise OSError(errno.EIO, "parent sync failed")

    def close(self, handle): self._event("close_audit")

    def unlink(self, parent, name):
        self._event("unlink", name)
        self.holder_exists = False

    def rmdir(self, parent, name):
        self._event("rmdir", name)
        self.directory_exists = False
        self.removed_lock_stat = NodeStat(
            self.post_rmdir_identity or self.lock_stat.identity, 503, 0o755,
            "directory", self.post_rmdir_nlink)


class NativeLaneTests(unittest.TestCase):
    def make_ports(self, **fs_options):
        fs = FakeFS(**fs_options)
        workspace = ParentBinding(fs.workspace, fs.workspace_stat.identity, lambda: True)
        private = ParentBinding(fs.private, fs.private_stat.identity, lambda: True)
        wrapper = ProcessIdentity(500, 503, "wrapper-start", BOOT)
        ports = NativeLanePorts(fs, workspace, private, wrapper, LABEL, lambda: TIME)
        return fs, ports, wrapper

    def acquire(self, fs_options=None):
        fs, ports, wrapper = self.make_ports(**(fs_options or {}))
        lock = ports.acquire(PACKET, NONCE, wrapper)
        return fs, ports, wrapper, lock

    def audit_for(self, lock):
        child = ProcessIdentity(501, 503, "child-start", BOOT)
        wait = OriginalWait(child, Disposition.SETTLED_HEALTHY.value << 8)
        proof = ReleaseProof(lock.binding, child, Disposition.SETTLED_HEALTHY,
            ClaimState.VERIFIED_CONSUMED, (child,), (wait,), "d" * 64)
        return WrapperAudit(lock.binding, wait, proof)

    def settle_audit(self, ports, lock):
        self.assertTrue(ports.persist_audit(self.audit_for(lock)))

    def test_positive_path_orders_descriptor_identity_durable_audit_then_unlink_and_rmdir(self):
        fs, ports, wrapper, lock = self.acquire()
        self.assertIs(type(lock), BoundLock)
        expected_holder = f"{LABEL} {TIME} pid={wrapper.pid}\n".encode()
        self.assertEqual(lock.binding.holder_bytes, expected_holder)
        self.settle_audit(ports, lock)
        self.assertTrue(ports.unlink_holder(lock))
        self.assertTrue(ports.remove_directory(lock))
        self.assertFalse(fs.holder_exists)
        self.assertFalse(fs.directory_exists)
        self.assertEqual(fs.removed_lock_stat.nlink, 0)
        names = [event[0] for event in fs.events]
        audit_write = next(e for e in fs.events if e[0] == "write_audit")
        audit_read = next(e for e in fs.events if e[0] == "read_audit")
        audit_fsync = next(e for e in fs.events if e[0] == "fsync_audit")
        self.assertIs(audit_write[1], fs.audit_handle)
        self.assertIs(audit_read[1], fs.audit_handle)
        self.assertIs(audit_fsync[1], fs.audit_handle)
        audit = json.loads(fs.audit_data)
        self.assertEqual(audit["proof"]["binding"]["holder_bytes"], expected_holder.hex())
        self.assertEqual(audit["proof"]["disposition"], Disposition.SETTLED_HEALTHY.value)
        self.assertLess(names.index("write_audit"), names.index("fsync_audit"))
        self.assertLess(names.index("fsync_audit"), names.index("fsync_private"))
        self.assertLess(names.index("fsync_private"), names.index("close_audit"))
        self.assertLess(names.index("close_audit"), names.index("unlink"))
        self.assertLess(names.index("unlink"), names.index("fstat_holder", names.index("unlink")))
        self.assertLess(names.index("fstat_holder", names.index("unlink")), names.index("rmdir"))
        self.assertEqual(names.count("unlink"), 1)
        self.assertEqual(names.count("rmdir"), 1)
        with self.assertRaises(RetainedError):
            ports.remove_directory(lock)
        self.assertEqual([e[0] for e in fs.events].count("rmdir"), 1)
        self.assertEqual(ports.post_rmdir_state, "absent")

    def test_only_definite_mkdir_eexist_is_a_clean_preexisting_refusal(self):
        fs, ports, wrapper = self.make_ports(mkdir_errno=errno.EEXIST)
        self.assertIsNone(ports.acquire(PACKET, NONCE, wrapper))
        self.assertEqual([e[0] for e in fs.events], ["fstat_workspace", "mkdir"])

    def test_owner_mode_and_parent_identity_fail_before_or_during_audit(self):
        fs, ports, wrapper = self.make_ports()
        fs.workspace_stat = NodeStat(fs.workspace_stat.identity, 502, 0o755,
                                     "directory", 5)
        with self.assertRaises(RetainedError):
            ports.acquire(PACKET, NONCE, wrapper)
        self.assertNotIn("mkdir", [e[0] for e in fs.events])

        fs, ports, wrapper, lock = self.acquire()
        fs.holder_stat = NodeStat(fs.holder_stat.identity, 503, 0o600, "regular", 1)
        with self.assertRaises(RetainedError):
            ports.verify_lock(lock)

        fs, ports, wrapper, lock = self.acquire()
        fs.private_stat = NodeStat(fs.private_stat.identity, 503, 0o755,
                                   "directory", 2)
        with self.assertRaises(RetainedError):
            ports.persist_audit(self.audit_for(lock))
        self.assertFalse(any(e[0] == "open" and e[1].startswith("held-writer-lane-")
                             for e in fs.events))

        fs = FakeFS()
        workspace_ok = [True]
        workspace = ParentBinding(fs.workspace, fs.workspace_stat.identity,
                                  lambda: workspace_ok[0])
        private = ParentBinding(fs.private, fs.private_stat.identity, lambda: True)
        wrapper = ProcessIdentity(500, 503, "wrapper-start", BOOT)
        ports = NativeLanePorts(fs, workspace, private, wrapper, LABEL, lambda: TIME)
        workspace_ok[0] = False
        with self.assertRaises(RetainedError):
            ports.acquire(PACKET, NONCE, wrapper)
        self.assertNotIn("mkdir", [e[0] for e in fs.events])
        fs, ports, wrapper = self.make_ports(mkdir_errno=errno.EACCES)
        with self.assertRaises(RetainedError):
            ports.acquire(PACKET, NONCE, wrapper)
        self.assertEqual([e[0] for e in fs.events], ["fstat_workspace", "mkdir"])

    def test_partial_holder_write_and_replacement_after_initial_name_sample_retain(self):
        for options in ({"holder_short_write": 1}, {"replace_lock": True}, {"lock_open_wrong": True}):
            with self.subTest(options=options):
                fs, ports, wrapper = self.make_ports(**options)
                with self.assertRaises(RetainedError):
                    ports.acquire(PACKET, NONCE, wrapper)
                self.assertNotIn("unlink", [e[0] for e in fs.events])
                self.assertNotIn("rmdir", [e[0] for e in fs.events])

        # The protocol cannot detect replacement before its first name sample;
        # the new name is then consistently pinned as the created lock.
        fs, ports, wrapper, lock = self.acquire({"pre_first_stat_replaced": True})
        self.assertEqual(lock.binding.lock, FileIdentity(1, 98))
        self.assertTrue(ports.verify_lock(lock))

    def test_holder_identity_bytes_inventory_and_parent_changes_retain(self):
        fs, ports, wrapper, lock = self.acquire()
        self.assertIsNotNone(lock)
        fs.holder_changed = True
        with self.assertRaises(RetainedError):
            ports.verify_lock(lock)
        self.assertNotIn("unlink", [e[0] for e in fs.events])

        fs, ports, wrapper, lock = self.acquire()
        fs.holder_data = b"substituted holder"
        with self.assertRaises(RetainedError):
            ports.verify_lock(lock)

        fs, ports, wrapper, lock = self.acquire()
        fs.replace_lock = True
        with self.assertRaises(RetainedError):
            ports.verify_lock(lock)

        fs, ports, wrapper, lock = self.acquire()
        fs.late_entry = True
        with self.assertRaises(RetainedError):
            ports.verify_lock(lock)

    def test_audit_existing_short_write_and_parent_sync_failure_never_remove(self):
        for options in ({"audit_short_write": 1}, {"parent_sync_fail": True},
                        {"fail": "fsync_audit"}, {"fail": "read_audit"}):
            with self.subTest(options=options):
                fs, ports, wrapper, lock = self.acquire(options)
                with self.assertRaises(RetainedError):
                    ports.persist_audit(self.audit_for(lock))
                with self.assertRaises(RetainedError):
                    ports.unlink_holder(lock)
                self.assertNotIn("unlink", [e[0] for e in fs.events])
                self.assertNotIn("rmdir", [e[0] for e in fs.events])

        fs, ports, wrapper, lock = self.acquire()
        audit = self.audit_for(lock)
        self.assertTrue(ports.persist_audit(audit))
        with self.assertRaises(RetainedError):
            ports.persist_audit(audit)
        self.assertNotIn("unlink", [e[0] for e in fs.events])

    def test_oversized_audit_is_refused_before_private_file_creation(self):
        fs, ports, wrapper, lock = self.acquire()
        child = ProcessIdentity(501, 503, "x" * 1500, BOOT)
        waits = [OriginalWait(child, Disposition.SETTLED_HEALTHY.value << 8)]
        identities = [child]
        for index in range(40):
            ident = ProcessIdentity(1000 + index, 503, "y" * 1500, BOOT)
            identities.append(ident)
            waits.append(OriginalWait(ident, 0))
        proof = ReleaseProof(lock.binding, child, Disposition.SETTLED_HEALTHY,
            ClaimState.VERIFIED_CONSUMED, tuple(identities), tuple(waits), "d" * 64)
        audit = WrapperAudit(lock.binding, waits[0], proof)
        with self.assertRaises(RetainedError):
            ports.persist_audit(audit)
        self.assertFalse(fs.audit_exists)
        self.assertFalse(any(e[0] == "open" and e[2] == "regular"
                             and e[-1] == 0o600 for e in fs.events))
        self.assertNotIn("unlink", [e[0] for e in fs.events])

        fs, ports, wrapper, lock = self.acquire()
        fs.audit_exists = True
        with self.assertRaises(RetainedError):
            ports.persist_audit(self.audit_for(lock))
        self.assertNotIn("unlink", [e[0] for e in fs.events])

    def test_cleanup_is_ordered_one_shot_and_post_unlink_uncertainty_never_retries(self):
        fs, ports, wrapper, lock = self.acquire()
        with self.assertRaises(RetainedError):
            ports.unlink_holder(lock)

        fs, ports, wrapper, lock = self.acquire()
        self.settle_audit(ports, lock)
        self.assertTrue(ports.unlink_holder(lock))
        with self.assertRaises(RetainedError):
            ports.unlink_holder(lock)
        with self.assertRaises(RetainedError):
            ports.remove_directory(BoundLock(lock.binding, lock.parent_handle, object()))
        self.assertFalse(ports.removed)

        fs, ports, wrapper, lock = self.acquire()
        self.settle_audit(ports, lock)
        fs.late_entry = True
        with self.assertRaises(RetainedError):
            ports.unlink_holder(lock)
        self.assertTrue(fs.holder_exists)
        self.assertNotIn("unlink", [e[0] for e in fs.events])

        # Test a mismatched lock object on a fresh, unlatched instance.
        fs, ports, wrapper, lock = self.acquire()
        before = len(fs.events)
        with self.assertRaises(RetainedError):
            ports.verify_lock(BoundLock(lock.binding, lock.parent_handle, object()))
        self.assertEqual(len(fs.events), before)

        fs, ports, wrapper, lock = self.acquire()
        self.settle_audit(ports, lock)
        ports.unlink_holder(lock)
        fs.late_entry = True
        with self.assertRaises(RetainedError):
            ports.remove_directory(lock)
        self.assertNotIn("rmdir", [e[0] for e in fs.events])

    def test_failed_rmdir_after_attempt_is_uncertain_and_not_retried(self):
        fs, ports, wrapper, lock = self.acquire()
        self.settle_audit(ports, lock)
        ports.unlink_holder(lock)
        fs.fail = "rmdir"
        with self.assertRaises(RemovalUncertain):
            ports.remove_directory(lock)
        self.assertEqual([e[0] for e in fs.events].count("rmdir"), 1)

    def test_successful_unlink_without_original_descriptor_proof_is_uncertain(self):
        for options in ({"post_unlink_nlink": 1},
                        {"post_unlink_identity": FileIdentity(1, 999)}):
            with self.subTest(options=options):
                fs, ports, wrapper, lock = self.acquire(options)
                self.settle_audit(ports, lock)
                with self.assertRaises(RemovalUncertain):
                    ports.unlink_holder(lock)
                self.assertTrue(ports.unlink_attempted)
                self.assertFalse(ports.unlinked)
                self.assertFalse(fs.holder_exists)
                self.assertNotIn("rmdir", [e[0] for e in fs.events])
                before = len(fs.events)
                with self.assertRaises(RemovalUncertain):
                    ports.unlink_holder(lock)
                self.assertEqual(len(fs.events), before)

    def test_successful_rmdir_requires_original_descriptor_nlink_and_identity(self):
        for options in ({"post_rmdir_nlink": 1},
                        {"post_rmdir_identity": FileIdentity(1, 999)}):
            with self.subTest(options=options):
                fs, ports, wrapper, lock = self.acquire(options)
                self.settle_audit(ports, lock)
                ports.unlink_holder(lock)
                with self.assertRaises(RemovalUncertain):
                    ports.remove_directory(lock)
                self.assertTrue(ports.rmdir_attempted)
                self.assertFalse(ports.removed)
                self.assertEqual(ports.post_rmdir_state, "unobserved")
                self.assertEqual(fs.removed_lock_stat.identity, options.get(
                    "post_rmdir_identity", lock.binding.lock))
                before = len(fs.events)
                with self.assertRaises(RemovalUncertain):
                    ports.remove_directory(lock)
                self.assertEqual(len(fs.events), before)

    def test_post_rmdir_original_present_or_replaced_name_is_not_claimed_removed(self):
        for state in ("original", "replaced"):
            with self.subTest(state=state):
                fs, ports, wrapper, lock = self.acquire({"after_rmdir": state})
                self.settle_audit(ports, lock)
                ports.unlink_holder(lock)
                with self.assertRaises(RemovalUncertain):
                    ports.remove_directory(lock)
                self.assertEqual(ports.post_rmdir_state,
                    "original-present" if state == "original" else "replaced")
                self.assertFalse(ports.removed)
                self.assertEqual([e[0] for e in fs.events].count("rmdir"), 1)
                before = len(fs.events)
                with self.assertRaises(RemovalUncertain):
                    ports.remove_directory(lock)
                self.assertEqual(len(fs.events), before)
        with self.assertRaises(RemovalUncertain):
            ports.remove_directory(lock)
        self.assertEqual([e[0] for e in fs.events].count("rmdir"), 1)

    def test_non_exception_interruption_latches_failure_without_later_effects(self):
        fs, ports, wrapper = self.make_ports()
        fs.fail = "write_holder"
        fs.write = lambda _handle, _data: (_ for _ in ()).throw(KeyboardInterrupt())
        with self.assertRaises(KeyboardInterrupt):
            ports.acquire(PACKET, NONCE, wrapper)
        event_count = len(fs.events)
        with self.assertRaises(KeyboardInterrupt):
            ports.acquire(PACKET, NONCE, wrapper)
        self.assertEqual(len(fs.events), event_count)
        self.assertNotIn("unlink", [e[0] for e in fs.events])
        self.assertNotIn("rmdir", [e[0] for e in fs.events])
        self.assertEqual(ports.interruption_evidence.stage, "acquire")
        self.assertEqual(ports.interruption_evidence.exception_type, "KeyboardInterrupt")
        self.assertEqual(ports.interruption_evidence.disposition, "retained")
        self.assertTrue(ports.interruption_evidence.acquisition_attempted)
        self.assertFalse(ports.interruption_evidence.unlink_attempted)
        self.assertFalse(ports.interruption_evidence.rmdir_attempted)
        self.assertIs(type(ports.disposition_evidence), RetainedError)

    def test_interruption_after_unlink_or_rmdir_attempt_records_uncertain_disposition(self):
        fs, ports, wrapper, lock = self.acquire()
        self.settle_audit(ports, lock)
        fs.interrupt_at = "unlink"
        with self.assertRaises(KeyboardInterrupt):
            ports.unlink_holder(lock)
        evidence = ports.interruption_evidence
        self.assertEqual((evidence.stage, evidence.exception_type, evidence.disposition),
                         ("unlink_holder", "KeyboardInterrupt", "removal-uncertain"))
        self.assertTrue(evidence.unlink_attempted)
        self.assertIs(type(ports.disposition_evidence), RemovalUncertain)
        before = len(fs.events)
        with self.assertRaises(KeyboardInterrupt):
            ports.remove_directory(lock)
        self.assertEqual(len(fs.events), before)

        fs, ports, wrapper, lock = self.acquire()
        self.settle_audit(ports, lock)
        ports.unlink_holder(lock)
        fs.interrupt_at = "rmdir"
        with self.assertRaises(KeyboardInterrupt):
            ports.remove_directory(lock)
        evidence = ports.interruption_evidence
        self.assertEqual((evidence.stage, evidence.exception_type, evidence.disposition),
                         ("remove_directory", "KeyboardInterrupt", "removal-uncertain"))
        self.assertTrue(evidence.unlink_attempted)
        self.assertTrue(evidence.rmdir_attempted)
        self.assertIs(type(ports.disposition_evidence), RemovalUncertain)
        before = len(fs.events)
        with self.assertRaises(KeyboardInterrupt):
            ports.remove_directory(lock)
        self.assertEqual(len(fs.events), before)


if __name__ == "__main__":
    unittest.main()
