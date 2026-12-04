"""Mock-only tests for the original-child keeper thread adapter."""

import unittest
from types import SimpleNamespace
from unittest import mock

from d16_runtime.held_guardian_keeper_thread import Adapter


NONCE = "a" * 32


class Pipe:
    def __init__(self, fd): self.fd, self.close_calls = fd, 0
    def fileno(self): return self.fd
    def close(self): self.close_calls += 1


class Child:
    def __init__(self, pid=81):
        self.pid, self.returncode = pid, None
        self.stdin, self.stdout, self.stderr = Pipe(10), Pipe(11), Pipe(12)
        self.wait = mock.Mock(side_effect=AssertionError("Popen.wait is forbidden"))
        self.poll = mock.Mock(side_effect=AssertionError("Popen.poll is forbidden"))


class Lock:
    def __enter__(self): return self
    def __exit__(self, *_): return False


class Event:
    def __init__(self): self.value, self.waits = False, []
    def set(self): self.value = True
    def is_set(self): return self.value
    def wait(self, seconds): self.waits.append(seconds); return self.value


class Thread:
    def __init__(self, target, action=None): self.target, self.action = target, action
    def start(self):
        if self.action: self.action(self.target)


class AdapterFixture(unittest.TestCase):
    def make_adapter(self, *, child=None, configure=None, read=None, waitpid=None,
                     decode=None, thread_action=None, sleep=None, event=None, now_ns=None):
        child = child or Child()
        self.configured, self.reads, self.waits, self.sleeps, self.threads = [], [], [], [], []
        self.event = event or Event()
        def set_blocking(fd, value):
            self.configured.append((fd, value))
            if configure: configure(fd, value)
        def read_pipe(fd, count):
            self.reads.append((fd, count))
            return read(fd, count) if read else None
        def wait_child(pid, option):
            self.waits.append((pid, option))
            return waitpid(pid, option) if waitpid else (0, 0)
        def park_sleep(seconds): self.sleeps.append(seconds)
        def thread_factory(*, target):
            thread = Thread(target, thread_action)
            self.threads.append(thread)
            return thread
        self.now = now_ns or (lambda: 2_000_000_000)
        self.adapter = Adapter(child, nonce=NONCE, spawn_start_ns=1_000_000_000,
            spawn_complete_ns=2_000_000_000, now_ns=self.now, read=read_pipe,
            set_blocking=set_blocking, waitpid=wait_child,
            waitstatus_to_exitcode=decode or (lambda status: 0 if status == 0 else 7),
            wnohang=1, thread_factory=thread_factory, lock=Lock(), event=self.event,
            sleep=sleep or park_sleep)
        return self.adapter, child


class KeeperThreadAdapterTests(AdapterFixture):
    def test_distinct_original_streams_are_configured_and_exact_zero_reads_settle(self):
        adapter, child = self.make_adapter(read=lambda _fd, _n: b"", waitpid=lambda pid, option: (pid, 0))
        adapter.start()
        self.assertEqual(self.configured, [(11, False), (12, False)])
        self.assertEqual(adapter.owner, None)  # Fake thread has not been scheduled.
        self.threads[0].target()
        snapshot = adapter.snapshot
        self.assertEqual(adapter.owner, "worker")
        self.assertTrue(snapshot.done)
        self.assertTrue(snapshot.stdout_eof)
        self.assertTrue(snapshot.stderr_eof)
        self.assertEqual(self.reads, [(11, 4096), (12, 4096)])
        self.assertEqual(self.waits, [(81, 1)])
        self.assertEqual(child.returncode, 0)
        child.wait.assert_not_called()
        child.poll.assert_not_called()

    def test_invalid_or_aliased_original_streams_refuse_before_effects(self):
        child = Child()
        child.stderr = child.stdout
        with self.assertRaisesRegex(ValueError, "distinct"):
            self.make_adapter(child=child)
        self.assertEqual(self.configured, [])

        for fd in (-1, "11", True):
            with self.subTest(fd=fd):
                child = Child()
                child.stdout = Pipe(fd)
                with self.assertRaisesRegex(ValueError, "descriptor"):
                    self.make_adapter(child=child)
                self.assertEqual(self.configured, [])

        child = Child()
        child.stderr = None
        with self.assertRaisesRegex(ValueError, "present"):
            self.make_adapter(child=child)
        self.assertEqual(self.configured, [])

    def test_invalid_pid_is_rejected_before_configuration_or_native_wait(self):
        for pid in (0, -1, True, "81", None):
            with self.subTest(pid=pid):
                child = Child(pid=pid)
                with self.assertRaisesRegex(ValueError, "pid"):
                    self.make_adapter(child=child)
                self.assertEqual(self.configured, [])
                self.assertEqual(self.waits, [])

    def test_native_wait_keeps_the_original_pid_even_if_child_attribute_changes(self):
        adapter, child = self.make_adapter(read=lambda _fd, _n: b"",
                                           waitpid=lambda pid, _option: (pid, 0))
        child.pid = 900
        adapter._claim("fallback")
        adapter._keeper._eof.update(stdout=True, stderr=True)
        snapshot = adapter._keeper.step()
        self.assertTrue(snapshot.done)
        self.assertEqual(self.waits, [(81, 1)])
        self.assertEqual(child.returncode, 0)
        self.assertEqual(self.reads, [])
        self.assertEqual(child.stdin.close_calls, 0)

        child = Child()
        child.stderr = Pipe(11)
        with self.assertRaisesRegex(ValueError, "distinct"):
            self.make_adapter(child=child)
        self.assertEqual(self.configured, [])

    def test_partial_nonblocking_setup_closes_original_stdin_once_and_never_reads(self):
        def fail_stderr(fd, _value):
            if fd == 12: raise OSError("injected fcntl failure")
        adapter, child = self.make_adapter(configure=fail_stderr, read=lambda *_: b"data")
        result = adapter.start()
        self.assertEqual(adapter.owner, "fallback")
        self.assertEqual(adapter.setup_error, "OSError")
        self.assertIn("setup_failure", result.faults)
        self.assertEqual(child.stdin.close_calls, 1)
        self.assertEqual(self.reads, [])
        self.assertEqual(self.waits, [])
        self.assertEqual(self.threads, [])

    def test_thread_failure_fallback_wins_and_late_worker_cannot_step(self):
        holder = {}
        def action(target): holder["target"] = target; raise RuntimeError("start failed before claim")
        adapter, child = self.make_adapter(read=lambda _fd, _n: b"", waitpid=lambda pid, option: (pid, 0),
                                           thread_action=action)
        adapter.start()
        self.assertEqual(adapter.owner, "fallback")
        self.assertTrue(adapter.wait_refusal is None)
        self.assertTrue(self.event.is_set())
        self.assertEqual(adapter.setup_error, "RuntimeError")
        self.assertIn("setup_failure", adapter.snapshot.faults)
        self.assertTrue(adapter.snapshot.done)
        self.assertTrue(adapter.snapshot.stdout_eof)
        self.assertTrue(adapter.snapshot.stderr_eof)
        self.assertEqual(child.stdin.close_calls, 1)
        self.assertEqual(child.returncode, 0)
        before = (len(self.reads), len(self.waits), child.stdin.close_calls)
        holder["target"]()  # Simulate a delayed native thread after fallback ownership.
        self.assertEqual((len(self.reads), len(self.waits), child.stdin.close_calls), before)

    def test_invalid_native_wait_reasons_are_preserved_and_never_retried(self):
        cases = (
            (lambda _pid, _option: (_ for _ in ()).throw(ChildProcessError(10, "no child")), "native_error", "ChildProcessError", 10, None, False),
            (lambda _pid, _option: [81, 0], "malformed_reply", None, None, None, False),
            (lambda _pid, _option: (999, 0), "wrong_pid", None, None, 999, False),
            (lambda pid, _option: (pid, 65536), "status_range", None, None, 81, True),
        )
        for reply, category, error_type, err_no, pid, matching in cases:
            with self.subTest(category=category):
                adapter, child = self.make_adapter(waitpid=reply)
                result = adapter._wait_child(child, .03)
                self.assertEqual(result, "invalid_native_wait")
                receipt = adapter.wait_refusal
                self.assertEqual(receipt.category, category)
                self.assertEqual(receipt.error_type, error_type)
                self.assertEqual(receipt.errno, err_no)
                self.assertEqual(receipt.pid, pid)
                self.assertEqual(receipt.matching_reap, matching)
                self.assertEqual(len(self.waits), 1)
                self.assertEqual(adapter._wait_child(child, .02), None)
                self.assertEqual(len(self.waits), 1)

    def test_matching_wait_decode_failure_records_that_original_was_reaped(self):
        adapter, child = self.make_adapter(waitpid=lambda pid, _option: (pid, 0x700),
            decode=lambda _status: (_ for _ in ()).throw(ValueError("bad status")))
        self.assertEqual(adapter._wait_child(child, .03), "invalid_native_wait")
        receipt = adapter.wait_refusal
        self.assertEqual(receipt.category, "decode")
        self.assertEqual(receipt.pid, 81)
        self.assertEqual(receipt.status, 0x700)
        self.assertTrue(receipt.matching_reap)
        self.assertIsNone(child.returncode)
        self.assertEqual(len(self.waits), 1)
        self.assertIsNone(adapter._wait_child(child, .02))
        self.assertEqual(len(self.waits), 1)

    def test_wait_refusal_survives_a_failed_park_without_a_second_wait(self):
        adapter, child = self.make_adapter(waitpid=lambda _pid, _option: (_ for _ in ()).throw(
            ChildProcessError(10, "ECHILD")), sleep=lambda _seconds: (_ for _ in ()).throw(
                OSError("scheduler failed")))
        adapter.request_stop()
        with self.assertRaisesRegex(OSError, "scheduler failed"):
            adapter._wait_child(child, .03)
        receipt = adapter.wait_refusal
        self.assertEqual(receipt.category, "native_error")
        self.assertEqual(receipt.error_type, "ChildProcessError")
        self.assertEqual(receipt.errno, 10)
        self.assertEqual(len(self.waits), 1)

    def test_worker_claim_before_thread_start_error_prevents_fallback_reentry(self):
        holder = {}
        def action(target):
            holder["target"] = target
            target()  # This fake runs synchronously; it is not a system thread.
            raise RuntimeError("start reported error after worker claim")
        adapter, child = self.make_adapter(read=lambda _fd, _n: b"", waitpid=lambda pid, option: (pid, 0),
                                           thread_action=action)
        adapter.start()
        self.assertEqual(adapter.owner, "worker")
        before = (len(self.reads), len(self.waits), child.stdin.close_calls)
        adapter._worker()
        self.assertEqual((len(self.reads), len(self.waits), child.stdin.close_calls), before)
        self.assertEqual(child.returncode, 0)

    def test_wait_requires_both_original_eofs_and_decodes_only_native_child_status(self):
        replies = iter(((0, 0), (81, 0)))
        adapter, child = self.make_adapter(read=lambda _fd, _n: None,
                                           waitpid=lambda _pid, _option: next(replies))
        keeper = adapter._keeper
        keeper._eof["stdout"] = True
        snapshot = keeper.step()
        self.assertFalse(self.waits)  # stderr has not reached read-zero EOF.
        self.assertFalse(snapshot.done)
        keeper._eof["stderr"] = True
        status = keeper.step()
        self.assertFalse(status.done)  # waitpid (0, 0) means still pending.
        status = keeper.step()
        self.assertTrue(status.done)
        self.assertEqual(child.returncode, 0)
        self.assertEqual(self.waits, [(81, 1), (81, 1)])

        adapter, child = self.make_adapter(waitpid=lambda _pid, _option: (999, 0))
        value = adapter._wait_child(child, .05)
        self.assertEqual(value, "invalid_native_wait")
        self.assertIsNone(child.returncode)
        self.assertEqual(self.waits, [(81, 1)])

    def test_echild_is_sticky_single_native_attempt_and_parks_before_and_after_stop(self):
        adapter, child = self.make_adapter(waitpid=lambda _pid, _option: (_ for _ in ()).throw(
            ChildProcessError("ECHILD")))
        adapter._claim("fallback")  # The test advances the already selected fake owner only.
        adapter._keeper._eof.update(stdout=True, stderr=True)
        snapshot = adapter._keeper.step()
        self.assertIn("wait_invalid", snapshot.faults)
        self.assertEqual(len(self.waits), 1)
        self.assertEqual(len(self.event.waits), 1)
        self.assertLessEqual(self.event.waits[0], .05)

        adapter.request_stop()
        self.assertTrue(self.event.is_set())
        snapshot = adapter._keeper.step()
        self.assertIn("wait_invalid", snapshot.faults)
        self.assertEqual(len(self.waits), 1)
        self.assertEqual(len(self.event.waits), 1)
        self.assertEqual(len(self.sleeps), 1)
        self.assertLessEqual(self.sleeps[0], .05)
        self.assertIsNone(child.returncode)

    def test_zero_wait_reply_parks_once_and_does_not_set_returncode(self):
        adapter, child = self.make_adapter(waitpid=lambda _pid, _option: (0, 0))
        self.assertIsNone(adapter._wait_child(child, .04))
        self.assertEqual(self.waits, [(81, 1)])
        self.assertEqual(self.event.waits, [.04])
        self.assertIsNone(child.returncode)

    def test_wait_decodes_only_exact_original_pid_with_bounded_native_status(self):
        decoder = mock.Mock(return_value=7)
        adapter, child = self.make_adapter(waitpid=lambda pid, _option: (pid, 0x700), decode=decoder)
        self.assertEqual(adapter._wait_child(child, .02), 7)
        decoder.assert_called_once_with(0x700)
        self.assertEqual(child.returncode, 7)

        decoder.reset_mock()
        adapter, child = self.make_adapter(waitpid=lambda pid, _option: (pid, 65536), decode=decoder)
        self.assertEqual(adapter._wait_child(child, .02), "invalid_native_wait")
        decoder.assert_not_called()
        self.assertIsNone(child.returncode)


if __name__ == "__main__":
    unittest.main()
