"""Fake-only tests for the private D16 observer transport."""

import unittest
from collections import deque
import os

from d16_runtime.held_observer import HeldObserver
from d16_runtime.policy import CustodyError, Identity


BOOT = "12345678-1234-4234-8234-123456789abc"


class Pipe:
    def __init__(self, name):
        self.name = name
        self.closed = False

    def close(self):
        self.closed = True


class Child:
    def __init__(self, wait_status=0):
        self.stdin = Pipe("stdin")
        self.stdout = Pipe("stdout")
        self.stderr = Pipe("stderr")
        self.status = None
        self.wait_status = wait_status
        self.wait_calls = []
        self.fail_wait = False

    def poll(self):
        return self.status

    def wait(self, timeout=None):
        self.wait_calls.append(timeout)
        if self.fail_wait:
            raise TimeoutError("injected unresolved original wait")
        return self.wait_status


class FakeIO:
    def __init__(self, *, replies=None, prelude=(b"\nrunning 1 test\n",),
                 close_stdout=None, close_stderr=(),
                 wait_status=0, reply_delays=None, emit_stderr_eof=True):
        self.child = Child(wait_status)
        prelude = tuple(prelude)
        self.data = {"stdout": deque(prelude), "stderr": deque()}
        self.replies = dict(replies or {})
        self.reply_delays = dict(reply_delays or {})
        self.delayed_reply = None
        self.first_reply = b"test d16_observer_server ... " not in b"".join(prelude)
        self.close_stdout = close_stdout
        self.close_stderr = tuple(close_stderr)
        self.emit_stderr_eof = emit_stderr_eof
        self.writes = []
        self.now = 1.0

    def read(self, stream, _size):
        if (stream.name == "stdout" and self.delayed_reply is not None
                and self.now >= self.delayed_reply[0]):
            chunk = self.delayed_reply[1]
            self.delayed_reply = None
        else:
            chunk = self.data[stream.name].popleft() if self.data[stream.name] else None
        if chunk is None:
            raise BlockingIOError()
        return chunk

    def write(self, stream, data):
        if stream is not self.child.stdin:
            raise AssertionError("write to non-stdin")
        self.writes.append(bytes(data))
        response = self.replies.get(bytes(data))
        if response is not None:
            if self.first_reply:
                response = b"test d16_observer_server ... " + response
                self.first_reply = False
            delay = self.reply_delays.get(bytes(data), 0)
            if delay:
                self.delayed_reply = (self.now + delay, response)
            else:
                self.data["stdout"].append(response)
        return len(data)

    def transport(self, *, deadline=290.0, spawned_at=0.0):
        def pause(delay):
            self.now += max(delay, .001)

        return HeldObserver(self.child, read=self.read, write=self.write,
                            clock=lambda: self.now, pause=pause,
                            spawned_at=spawned_at, deadline=deadline)


def _close_on_stdin(fake):
    original_close = fake.child.stdin.close

    def close():
        original_close()
        if fake.close_stdout is None:
            if fake.writes:
                ending = (b"ok\n\n" +
                          b"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
                          b"3 filtered out; finished in 0.01s\n\n")
            else:
                ending = (b"test d16_observer_server ... ok\n\n" +
                          b"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
                          b"3 filtered out; finished in 0.01s\n\n")
            fake.data["stdout"].extend((ending, b""))
        else:
            fake.data["stdout"].extend(fake.close_stdout + (b"",))
        fake.data["stderr"].extend(fake.close_stderr)
        if fake.emit_stderr_eof:
            fake.data["stderr"].append(b"")

    fake.child.stdin.close = close


def _register_all(fake, observer):
    for role, pid in (("owner", 501), ("writer", 502), ("fake", 503)):
        identity = Identity(pid, 100, pid, BOOT)
        command = (f"register {role} {pid} 100 {pid} {BOOT} "
                   f"{os.fsencode('/usr/bin/harflow-ctl').hex()}\n").encode()
        fake.replies[command] = b"D16/1 registered\n"
        observer.register(role, identity, "/usr/bin/harflow-ctl")
    fake.replies[b"seal\n"] = b"D16/1 sealed\n"
    observer.seal()


class HeldObserverTests(unittest.TestCase):
    def test_deadline_must_leave_server_lifetime_margin(self):
        fake = FakeIO()
        fake.now = 10.0
        with self.assertRaises(CustodyError):
            fake.transport(spawned_at=10.0, deadline=310.01)
        self.assertEqual(fake.writes, [])

    def test_short_write_is_recorded_as_unresolved_without_retry(self):
        fake = FakeIO(prelude=(b"\nrunning 1 test\n",))
        fake.write = lambda _stream, data: len(data) - 1
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.sample(501)
        self.assertEqual(len(fake.writes), 0)
        self.assertTrue(observer.errors)
        self.assertEqual(len(observer.exchanges), 1)
        self.assertIsNone(observer.exchanges[0]["reply"])

    def test_blocked_write_is_uncertain_and_never_retried(self):
        fake = FakeIO(replies={b"sample 501\n": b"D16/1 sample 501\n"})

        def blocked_write(_stream, _data):
            fake.writes.append(b"sample 501\n")
            raise BlockingIOError("injected blocked pipe")

        fake.write = blocked_write
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.sample(501)
        self.assertEqual(fake.writes, [b"sample 501\n"])
        self.assertTrue(any("delivery unresolved" in error for error in observer.errors))
        self.assertEqual(len(observer.exchanges), 1)

    def test_server_startup_chatter_is_retained_separately_from_reply(self):
        reply = (b"D16/1 sample 501 100 23 "
                 b"12345678-1234-4234-8234-123456789abc 7 501 501 0 "
                 + os.fsencode("/usr/bin/harflow-ctl").hex().encode() + b"\n")
        fake = FakeIO(prelude=(b"\nrunning 1 test\n",),
                      replies={b"sample 501\n": reply})
        observer = fake.transport()
        sample = observer.sample(501)
        self.assertEqual(sample["identity"], Identity(501, 100, 23, BOOT))
        self.assertEqual(observer.exchanges[0]["reply"], reply)
        self.assertEqual(observer.raw_stdout,
                         bytearray(b"\nrunning 1 test\ntest d16_observer_server ... " + reply))
        self.assertEqual(fake.writes, [b"sample 501\n"])

    def test_split_libtest_name_prefix_is_completed_by_first_reply(self):
        reply = (b"D16/1 sample 501 100 23 " + BOOT.encode()
                 + b" 7 501 501 0 " + os.fsencode("/usr/bin/harflow-ctl").hex().encode()
                 + b"\n")
        prefix = b"\nrunning 1 test\ntest d16_observer_server ... "
        fake = FakeIO(prelude=(prefix,), replies={b"sample 501\n": reply})
        observer = fake.transport()
        self.assertEqual(observer.sample(501)["identity"], Identity(501, 100, 23, BOOT))
        self.assertEqual(observer.raw_stdout, bytearray(prefix + reply))
        self.assertEqual(observer.exchanges[0]["reply"], reply)

    def test_unsolicited_reply_is_rejected_before_request_is_written(self):
        fake = FakeIO(prelude=(b"\nrunning 1 test\n", b"D16/1 registered\n"))
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.sample(501)
        self.assertEqual(fake.writes, [])
        self.assertTrue(any("unsolicited" in error for error in observer.errors))

    def test_511_request_budget_refuses_next_request_without_poisoning_close(self):
        fake = FakeIO()
        _close_on_stdin(fake)
        observer = fake.transport()
        observer.requests = 511
        with self.assertRaises(CustodyError):
            observer.sample(501)
        self.assertEqual(observer.requests, 511)
        self.assertEqual(fake.writes, [])
        self.assertFalse(observer.errors)
        self.assertEqual(observer.close(), 0)

    def test_early_original_exit_is_recorded_before_any_command(self):
        fake = FakeIO()
        fake.child.status = 17
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.sample(501)
        self.assertEqual(observer.early_exit_result, 17)
        self.assertEqual(fake.writes, [])

    def test_read_zero_before_request_prevents_write(self):
        fake = FakeIO(prelude=(b"",))
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.sample(501)
        self.assertTrue(observer.stdout_eof)
        self.assertEqual(fake.writes, [])

    def test_wrong_registration_ack_is_preserved_as_a_protocol_error(self):
        fake = FakeIO(replies={b"register owner 501 100 501 " + BOOT.encode()
                               + b" 2f7573722f62696e2f686172666c6f772d63746c\n":
                               b"D16/1 sealed\n"})
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.register("owner", Identity(501, 100, 501, BOOT),
                              "/usr/bin/harflow-ctl")
        self.assertTrue(any("ACK mismatch" in error for error in observer.errors))
        self.assertEqual(observer.roles, {})
        self.assertEqual(observer.exchanges[0]["reply"], b"D16/1 sealed\n")

    def test_malformed_and_extra_sample_fields_are_refused(self):
        valid = (b"D16/1 sample 501 100 23 " + BOOT.encode()
                 + b" 7 501 501 0 " + os.fsencode("/usr/bin/harflow-ctl").hex().encode())
        replies = (valid + b" 2\n", valid + b" extra\n")
        for reply in replies:
            with self.subTest(reply_suffix=reply[-8:]):
                fake = FakeIO(replies={b"sample 501\n": reply})
                observer = fake.transport()
                with self.assertRaises(CustodyError):
                    observer.sample(501)
                self.assertEqual(len(fake.writes), 1)
                self.assertTrue(any("sample validation" in error for error in observer.errors))

    def test_observe_preserves_unknown_as_an_unqualified_status(self):
        reply = b"D16/1 observation Unknown\n"
        fake = FakeIO(prelude=(b"\nrunning 1 test\n",),
                      replies={b"observe writer\n": reply})
        observer = fake.transport()
        _register_all(fake, observer)
        self.assertEqual(observer.observe("writer"), "unknown")
        self.assertFalse(observer.errors)
        self.assertEqual(fake.writes[-1], b"observe writer\n")

    def test_all_five_exact_observations_keep_their_distinct_status(self):
        for status in ("Matching", "Exited", "Dead", "Mismatch", "Unknown"):
            with self.subTest(status=status):
                fake = FakeIO(replies={b"observe writer\n":
                                       f"D16/1 observation {status}\n".encode()})
                observer = fake.transport()
                _register_all(fake, observer)
                self.assertEqual(observer.observe("writer"), status.lower())

    def test_pending_helper_on_request_response_is_retained_and_stops_requests(self):
        refusal = b"D16/1 refused pending-helper 733\n"
        fake = FakeIO(replies={b"observe writer\n": refusal})
        observer = fake.transport()
        _register_all(fake, observer)
        with self.assertRaises(CustodyError):
            observer.observe("writer")
        self.assertEqual(observer.pending_helpers, {733})
        self.assertEqual(fake.writes[-1], b"observe writer\n")
        self.assertEqual(fake.writes.count(b"observe writer\n"), 1)

    def test_valid_observation_that_exceeds_operation_budget_is_unresolved(self):
        replies = {b"observe writer\n": b"D16/1 observation Dead\n"}
        fake = FakeIO(replies=replies, reply_delays={b"observe writer\n": 2.01})
        observer = fake.transport()
        _register_all(fake, observer)
        with self.assertRaises(CustodyError):
            observer.observe("writer")
        self.assertTrue(any("request incomplete" in error for error in observer.errors))
        self.assertEqual(fake.writes.count(b"observe writer\n"), 1)

    def test_unexpected_or_reformatted_libtest_startup_never_sends_request(self):
        for chunks in ((b"\nRunning 1 test\n",),
                       (b"\nrunning 1 test\n", b"test d16_observer_SERVER ... ")):
            with self.subTest(chunks=chunks):
                fake = FakeIO(prelude=chunks)
                observer = fake.transport()
                with self.assertRaises(CustodyError):
                    observer.sample(501)
                self.assertEqual(fake.writes, [])
                self.assertTrue(observer.errors)

    def test_reformatted_libtest_result_is_not_accepted_at_close(self):
        fake = FakeIO(close_stdout=(
            b"test d16_observer_server ... ok\n\n"
            b"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; "
            b"finished in 0.01 seconds\n\n",))
        _close_on_stdin(fake)
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.close()
        self.assertTrue(observer.stdout_eof)
        self.assertTrue(observer.stderr_eof)
        self.assertEqual(observer.wait_result, 0)
        self.assertTrue(any("libtest framing" in error for error in observer.errors))

    def test_local_invalid_sample_request_keeps_clean_close_available(self):
        fake = FakeIO()
        _close_on_stdin(fake)
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.sample(1)
        self.assertEqual(fake.writes, [])
        self.assertFalse(observer.errors)
        self.assertEqual(observer.close(), 0)

    def test_close_requires_both_real_eofs_and_original_zero_wait(self):
        fake = FakeIO()
        _close_on_stdin(fake)
        observer = fake.transport()
        observer.close()
        self.assertTrue(fake.child.stdin.closed)
        self.assertTrue(observer.stdout_eof)
        self.assertTrue(observer.stderr_eof)
        self.assertEqual(observer.wait_result, 0)
        self.assertEqual(len(fake.child.wait_calls), 1)

    def test_nonzero_original_wait_keeps_evidence_and_refuses_clean_close(self):
        fake = FakeIO(wait_status=9)
        _close_on_stdin(fake)
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.close()
        self.assertTrue(observer.stdout_eof)
        self.assertTrue(observer.stderr_eof)
        self.assertEqual(observer.wait_result, 9)

    def test_wait_timeout_after_both_eofs_retains_eof_without_claiming_wait(self):
        fake = FakeIO()
        fake.child.fail_wait = True
        _close_on_stdin(fake)
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.close()
        self.assertTrue(observer.stdout_eof)
        self.assertTrue(observer.stderr_eof)
        self.assertIsNone(observer.wait_result)
        self.assertEqual(len(fake.child.wait_calls), 1)

    def test_exactly_one_output_eof_does_not_claim_complete_observer_custody(self):
        fake = FakeIO(emit_stderr_eof=False)
        _close_on_stdin(fake)
        observer = fake.transport(deadline=1.05)
        with self.assertRaises(CustodyError):
            observer.close()
        self.assertTrue(observer.stdout_eof)
        self.assertFalse(observer.stderr_eof)
        self.assertIsNone(observer.wait_result)

    def test_missing_eof_and_live_wait_remain_unresolved(self):
        fake = FakeIO()
        observer = fake.transport(deadline=1.05)
        with self.assertRaises(CustodyError):
            observer.close()
        self.assertIsNone(observer.wait_result)
        self.assertFalse(observer.stdout_eof)
        self.assertFalse(observer.stderr_eof)

    def test_pending_helper_after_input_close_is_adverse_evidence(self):
        fake = FakeIO(prelude=(), close_stdout=(b"\nrunning 1 test\n"
                                    b"test d16_observer_server ... D16/1 refused pending-helper 733\n",),
                      close_stderr=(b"panicked at observer server\n",), wait_status=101)
        _close_on_stdin(fake)
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.close()
        self.assertEqual(observer.pending_helpers, {733})
        self.assertIn(b"pending-helper", observer.raw_stdout)
        self.assertTrue(observer.stdout_eof)
        self.assertTrue(observer.stderr_eof)
        self.assertEqual(observer.wait_result, 101)

    def test_oversized_pending_helper_pid_still_drains_original_custody(self):
        refusal = (b"\nrunning 1 test\ntest d16_observer_server ... "
                   b"D16/1 refused pending-helper " + b"7" * 5000 + b"\n")
        fake = FakeIO(prelude=(), close_stdout=(refusal,),
                      close_stderr=(b"panicked at observer server\n",), wait_status=101)
        _close_on_stdin(fake)
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.close()
        self.assertTrue(observer.stdout_eof)
        self.assertTrue(observer.stderr_eof)
        self.assertEqual(observer.wait_result, 101)
        self.assertFalse(observer.pending_helpers)
        self.assertTrue(any("pending helper PID bounds" in error for error in observer.errors))

    def test_action_command_is_unavailable_from_transport(self):
        observer = FakeIO().transport()
        self.assertFalse(hasattr(observer, "signal"))
        self.assertFalse(hasattr(observer, "command"))

    def test_duplicate_protocol_reply_is_adverse_and_not_retried(self):
        reply = (b"D16/1 sample 501 100 23 " + BOOT.encode()
                 + b" 7 501 501 0 " + os.fsencode("/usr/bin/harflow-ctl").hex().encode()
                 + b"\nD16/1 sample 501 100 23 " + BOOT.encode()
                 + b" 7 501 501 0 " + os.fsencode("/usr/bin/harflow-ctl").hex().encode()
                 + b"\n")
        fake = FakeIO(replies={b"sample 501\n": reply})
        observer = fake.transport()
        with self.assertRaises(CustodyError):
            observer.sample(501)
        self.assertEqual(fake.writes, [b"sample 501\n"])
        self.assertTrue(any("duplicate" in error for error in observer.errors))

    def test_stderr_and_output_overflow_preserve_eof_and_wait_evidence(self):
        cases = (
            (b"diagnostic\n", "observer stderr"),
            (b"x" * (1024 * 1024 + 1), "observer total output cap"),
        )
        for payload, expected_error in cases:
            with self.subTest(expected_error=expected_error):
                fake = FakeIO(close_stdout=(payload,))
                if expected_error == "observer stderr":
                    fake.close_stderr = (payload,)
                _close_on_stdin(fake)
                observer = fake.transport()
                with self.assertRaises(CustodyError):
                    observer.close()
                self.assertTrue(observer.stdout_eof)
                self.assertTrue(observer.stderr_eof)
                self.assertEqual(observer.wait_result, 0)
                self.assertTrue(any(expected_error in error for error in observer.errors))


if __name__ == "__main__":
    unittest.main()
