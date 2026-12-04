"""Fake-only tests for retained original-child acquisition and dual-pipe drain."""

import unittest
import selectors
from types import SimpleNamespace

from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.held_writer_owned_transport import OwnedCapture
from d16_runtime.policy import CustodyError


class Clock:
    def __init__(self, value=100): self.value = value
    def __call__(self):
        self.value += 1
        return self.value


class Original:
    def __init__(self, pid=421, *, stdout=None, stderr=None, stdin=None):
        self.pid = pid
        self.stdin = object() if stdin is None else stdin
        self.stdout = object() if stdout is None else stdout
        self.stderr = object() if stderr is None else stderr
        self.returncode = None


class Selector:
    def __init__(self, plan=()):
        self.plan = list(plan)
        self.registered, self.calls, self.timeouts, self.unregistered = {}, [], [], []
        self.registrations = []
    def register(self, stream, events, label):
        self.registered[label] = stream
        self.registrations.append((stream, events, label))
    def unregister(self, stream):
        self.unregistered.append(stream)
        for label, value in tuple(self.registered.items()):
            if value is stream: del self.registered[label]
    def select(self, timeout):
        self.calls.append(tuple(self.registered))
        self.timeouts.append(timeout)
        return self.plan.pop(0) if self.plan else []


def event(selector, label):
    stream = selector.registered[label]
    return SimpleNamespace(fileobj=stream, data=label), 1


class OwnedCaptureTests(unittest.TestCase):
    CEILING = 1024

    def make_capture(self, *, original=None, popen=None, retained=None, unknown=None,
                     waitpid=None, selector=None, reader=None, clock=None,
                     nonblocking=None, native_wait_factory=None, recorder=None,
                     max_stream_bytes=128, read_size=16, quantum=50,
                     proof_timing=False):
        original = Original() if original is None else original
        retained = [] if retained is None else retained
        calls = []
        selector = Selector() if selector is None else selector
        clock = Clock() if clock is None else clock
        waitpid = (lambda pid, flags: (pid, 0)) if waitpid is None else waitpid
        recorder = (lambda *args: None) if recorder is None else recorder
        def popen_fn(*args, **kwargs):
            calls.append(("popen", args, kwargs))
            return original
        def retain(value):
            calls.append(("retain", value))
            retained.append(value)
        def wait_factory(value):
            calls.append(("wait_factory", value))
            if native_wait_factory is not None:
                return native_wait_factory(value)
            return NativeWait(value, original_type=Original, waitpid=waitpid,
                now_ns=clock, park=lambda delay: calls.append(("park", delay)),
                recorder=recorder)
        def set_nonblocking(stream): calls.append(("nonblocking", stream))
        capture = OwnedCapture(popen=popen_fn if popen is None else popen,
            original_type=Original, retain=retain,
            unknown_acquisition=(lambda value: calls.append(("unknown", value)))
                if unknown is None else unknown,
            native_wait_factory=wait_factory, selector_factory=lambda: selector,
            set_nonblocking=set_nonblocking if nonblocking is None else nonblocking,
            raw_read=(lambda stream, size: b"") if reader is None else reader,
            now_ns=clock, park=lambda delay: calls.append(("capture-park", delay)),
            pipe_token=object(), max_stream_bytes=max_stream_bytes,
            read_size=read_size, selection_quantum_ns=quantum,
            proof_timing=proof_timing)
        return capture, original, retained, calls, selector, clock, waitpid, recorder

    def start(self, capture, *, deadline=10_000, stdout_cap=32,
              stderr_cap=32, stdin=None, policy="inherited"):
        return capture.spawn(("/pinned/tool", "arg"), cwd="/scratch",
            env={"LC_ALL": "C"}, stdin=stdin, stdin_policy=policy,
            deadline_ns=deadline, stdout_cap=stdout_cap, stderr_cap=stderr_cap)

    def test_valid_popen_receives_exact_closed_kwargs_and_raw_original_is_retained_first(self):
        original = Original()
        retained, order, captured_kwargs = [], [], {}
        selector = Selector()
        clock = Clock()
        def popen(argv, **kwargs):
            order.append("popen")
            captured_kwargs.update(kwargs)
            self.assertEqual(argv, ("/pinned/tool", "arg"))
            return original
        def retain(child):
            order.append("retain")
            retained.append(child)
        def waiter_factory(child):
            order.append("waiter")
            self.assertEqual(retained, [original])
            return NativeWait(child, original_type=Original,
                waitpid=lambda pid, flags: (pid, 0), now_ns=clock,
                park=lambda delay: None, recorder=lambda *args: None)
        def nonblocking(stream): order.append(("nonblocking", stream))
        # Use a separate constructor so the Popen and waiter order are explicit.
        pipe = object()
        capture = OwnedCapture(popen=popen, original_type=Original, retain=retain,
            unknown_acquisition=lambda child: order.append(("unknown", child)),
            native_wait_factory=waiter_factory, selector_factory=lambda: selector,
            set_nonblocking=nonblocking, raw_read=lambda stream, size: b"",
            now_ns=clock, park=lambda delay: None, pipe_token=pipe,
            max_stream_bytes=128, read_size=16, selection_quantum_ns=50)
        self.start(capture, stdin=None, policy="inherited")
        self.assertEqual(order[:3], ["popen", "retain", "waiter"])
        self.assertEqual(captured_kwargs, dict(cwd="/scratch", env={"LC_ALL": "C"},
            stdin=None, stdout=pipe, stderr=pipe, close_fds=True, pass_fds=(),
            bufsize=0, restore_signals=True))
        self.assertEqual([name for name, _ in selector.registered.items()], ["stdout", "stderr"])
        self.assertEqual([row[1:] for row in selector.registrations],
                         [(selectors.EVENT_READ, "stdout"), (selectors.EVENT_READ, "stderr")])
        self.assertEqual([row[0] for row in order if isinstance(row, tuple) and row[0] == "nonblocking"],
                         ["nonblocking", "nonblocking"])

    def test_all_invalid_capture_profiles_refuse_before_popen(self):
        invalid = (
            dict(stdin=object(), policy="inherited"),
            dict(stdin=None, policy="nonterminal"),
            dict(stdin=None, policy="unknown"),
            dict(stdin=None, policy="inherited", deadline=0),
            dict(stdin=None, policy="inherited", stdout_cap=0),
            dict(stdin=None, policy="inherited", stderr_cap=129),
            dict(stdin=None, policy="inherited", stdout_cap=True),
        )
        for options in invalid:
            with self.subTest(options=options):
                calls = []
                capture, *_ = self.make_capture(popen=lambda *a, **k:
                    (calls.append("popen") or Original()), max_stream_bytes=128)
                args = dict(deadline=1000, stdout_cap=16, stderr_cap=16)
                args.update(options)
                with self.assertRaises(CustodyError): self.start(capture, **args)
                self.assertEqual(calls, [])
                with self.assertRaises(CustodyError): self.start(capture)
                self.assertEqual(calls, [])

        # Constructor-level bounds also reject before a Popen port can exist.
        for read_size, quantum in ((0, 1), (129, 1), (1, 0)):
            with self.subTest(read_size=read_size, quantum=quantum):
                with self.assertRaises(CustodyError):
                    self.make_capture(read_size=read_size, quantum=quantum)

    def test_initial_clock_refusal_precedes_spawn_and_latches(self):
        calls = []
        capture, *_ = self.make_capture(
            popen=lambda *a, **k: (calls.append("popen") or Original()),
            clock=lambda: 10_001)
        with self.assertRaises(CustodyError): self.start(capture, deadline=10_000)
        self.assertEqual(calls, [])
        with self.assertRaises(CustodyError): self.start(capture)
        self.assertEqual(calls, [])

    def test_uncertain_popen_and_retain_failures_preserve_or_report_raw_origin_once(self):
        unknown = []
        popen_error = OSError("Popen outcome unknown")
        capture, _original, _retained, calls, *_ = self.make_capture(
            popen=lambda *a, **k: (calls.append("popen") or (_ for _ in ()).throw(popen_error)),
            unknown=lambda value: unknown.append(value))
        with self.assertRaises(CustodyError): self.start(capture)
        self.assertEqual(unknown, [None])
        self.assertEqual(calls.count("popen"), 1)
        with self.assertRaises(CustodyError): capture.drain()
        self.assertEqual(calls.count("popen"), 1)

        original = Original(); unknown = []; retain_calls = []
        def retain_error(value):
            retain_calls.append(value)
            raise RuntimeError("retain failed")
        capture, *_ = self.make_capture(original=original, retained=[],
            unknown=lambda value: unknown.append(value))
        capture._retain = retain_error
        with self.assertRaises(CustodyError): self.start(capture)
        self.assertEqual(retain_calls, [original])
        self.assertEqual(unknown, [original])
        self.assertIs(capture.original, original)

    def test_raw_original_is_retained_before_wait_wrapper_and_setup_failure_is_not_retried(self):
        original = Original(); retained = []; order = []; unknown = []
        def wait_factory(child):
            order.append("wait-wrapper")
            self.assertEqual(retained, [original])
            raise RuntimeError("wait wrapper setup failed")
        capture, *_ = self.make_capture(original=original, retained=retained,
            native_wait_factory=wait_factory, unknown=lambda value: unknown.append(value))
        with self.assertRaises(CustodyError): self.start(capture)
        self.assertEqual(retained, [original])
        self.assertEqual(unknown, [])
        self.assertEqual(order, ["wait-wrapper"])
        with self.assertRaises(CustodyError): self.start(capture)
        self.assertEqual(order, ["wait-wrapper"])

    def test_nonmatching_native_wrapper_and_aliased_streams_refuse_after_retention(self):
        original = Original(); retained = []
        other = Original(pid=422)
        capture, *_ = self.make_capture(original=original, retained=retained,
            native_wait_factory=lambda child: NativeWait(other, original_type=Original,
                waitpid=lambda pid, flags: (pid, 0), now_ns=lambda: 1,
                park=lambda _: None, recorder=lambda *args: None))
        with self.assertRaises(CustodyError): self.start(capture)
        self.assertEqual(retained, [original])

        shared = object(); original = Original(stdout=shared, stderr=shared); retained = []
        capture, *_ = self.make_capture(original=original, retained=retained)
        with self.assertRaises(CustodyError): self.start(capture)
        self.assertEqual(retained, [original])

    def test_dual_stream_drain_is_fair_bounded_and_waits_only_after_both_real_eofs(self):
        original = Original(); clock = Clock(100)
        selector = Selector()
        read_events = []
        wait_calls = []
        capture_ref = []
        def reader(stream, size):
            label = "stdout" if stream is original.stdout else "stderr"
            read_events.append((label, size))
            if label == "stdout":
                return [b"ab", b"cd", b""][len([x for x in read_events if x[0] == "stdout"])-1]
            return b""
        def waitpid(pid, flags):
            wait_calls.append((pid, flags))
            self.assertEqual(capture_ref[0].eof, {"stdout": True, "stderr": True})
            return (0, 0) if len(wait_calls) == 1 else (pid, 0)
        capture, *_ = self.make_capture(original=original, selector=selector,
            reader=reader, clock=clock, waitpid=waitpid)
        capture_ref.append(capture)
        # Repeated both-ready turns ensure stdout cannot starve stderr; the first
        # stderr read reaches EOF while stdout continues receiving bounded turns.
        self.start(capture, stdout_cap=8, stderr_cap=8)
        selector.plan = [[event(selector, "stdout"), event(selector, "stderr")],
                         [event(selector, "stdout")], [event(selector, "stdout")]]
        self.assertEqual(capture.drain(), 0)
        self.assertEqual(bytes(capture.captured["stdout"]), b"abcd")
        self.assertEqual(bytes(capture.captured["stderr"]), b"")
        self.assertTrue(capture.settled)
        self.assertEqual([label for label, _size in read_events], ["stdout", "stderr", "stdout", "stdout"])
        self.assertTrue(all(size <= 9 for _label, size in read_events))
        self.assertEqual(len(wait_calls), 2)
        self.assertEqual(selector.unregistered, [original.stderr, original.stdout])
        self.assertTrue(all(timeout <= .00000005 for timeout in selector.timeouts))
        with self.assertRaises(CustodyError): capture.drain()

    def test_would_block_none_and_eof_are_distinct_and_unregistered_only_on_zero_read(self):
        original = Original(); selector = Selector(); clock = Clock()
        reads = {"stdout": 0, "stderr": 0}
        def reader(stream, size):
            label = "stdout" if stream is original.stdout else "stderr"
            reads[label] += 1
            if label == "stdout":
                if reads[label] == 1: raise BlockingIOError()
                if reads[label] == 2: return None
            return b""
        capture, *_ = self.make_capture(original=original, selector=selector,
            reader=reader, clock=clock)
        self.start(capture)
        selector.plan = [[event(selector, "stdout"), event(selector, "stderr")],
                         [event(selector, "stdout")], [event(selector, "stdout")]]
        self.assertEqual(capture.drain(), 0)
        self.assertTrue(capture.eof["stdout"] and capture.eof["stderr"])
        self.assertEqual(reads, {"stdout": 3, "stderr": 1})
        self.assertEqual(selector.unregistered, [original.stderr, original.stdout])

    def test_wrong_keys_overflow_and_malformed_reads_latch_without_wait_or_retry(self):
        cases = (
            (lambda c: [(SimpleNamespace(data="stderr",
                                         fileobj=c.selector.registered["stdout"]), 1)],
             lambda stream, size: b"x", 8),
            (lambda c: [event(c.selector, "stdout"), event(c.selector, "stderr")],
             lambda stream, size: b"x" * (size+1), 4),
            (lambda c: [event(c.selector, "stdout")],
             lambda stream, size: "not bytes", 8),
        )
        for plan, reader, cap in cases:
            with self.subTest(cap=cap):
                wait_calls = []
                capture, *_ = self.make_capture(reader=reader,
                    waitpid=lambda pid, flags: (wait_calls.append(pid) or (pid, 0)))
                self.start(capture, stdout_cap=cap, stderr_cap=cap)
                capture.selector.plan = [plan(capture)]
                with self.assertRaises(CustodyError) as caught: capture.drain()
                self.assertFalse(capture.settled)
                self.assertEqual(wait_calls, [])
                with self.assertRaises(CustodyError) as later: capture.drain()
                self.assertIs(later.exception, caught.exception)
                self.assertEqual(wait_calls, [])

    def test_backward_clock_and_expiry_before_eof_refuse_before_native_wait(self):
        times = iter((10, 11, 12, 13, 9))
        wait_calls = []
        capture, *_ = self.make_capture(clock=lambda: next(times),
            waitpid=lambda pid, flags: (wait_calls.append(pid) or (pid, 0)))
        self.start(capture, deadline=100)
        capture.selector.plan = [[event(capture.selector, "stdout")]]
        with self.assertRaises(CustodyError): capture.drain()
        self.assertEqual(wait_calls, [])

        class ExpiringClock:
            value = 100
            def __call__(self): self.value += 1; return self.value
        clock = ExpiringClock(); wait_calls = []
        capture, *_ = self.make_capture(clock=clock,
            reader=lambda stream, size: b"", waitpid=lambda pid, flags:
                (wait_calls.append(pid) or (pid, 0)))
        self.start(capture, deadline=1000)
        def expire_before_service(timeout):
            clock.value = 1000
            return [event(capture.selector, "stdout"), event(capture.selector, "stderr")]
        capture.selector.select = expire_before_service
        with self.assertRaises(CustodyError): capture.drain()
        self.assertEqual(wait_calls, [])
        self.assertFalse(any(capture.eof.values()))

    def test_expiry_after_native_terminal_preserves_exact_wait_and_never_repolls(self):
        class ExpiringClock:
            value = 100
            def __call__(self): self.value += 1; return self.value
        clock = ExpiringClock(); wait_calls = []; capture_ref = []
        def waitpid(pid, flags):
            wait_calls.append((pid, flags))
            self.assertTrue(all(capture_ref[0].eof.values()))
            clock.value = 200
            return (pid, 0)
        capture, *_ = self.make_capture(clock=clock,
            reader=lambda stream, size: b"", waitpid=waitpid)
        capture_ref.append(capture)
        self.start(capture, deadline=200)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        with self.assertRaises(CustodyError): capture.drain()
        self.assertEqual(capture.native_wait.raw_result, (capture.original.pid, 0))
        self.assertEqual(capture.raw_wait_result, (capture.original.pid, 0))
        self.assertEqual(capture.observed_returncode, 0)
        self.assertEqual(wait_calls, [(capture.original.pid, __import__("os").WNOHANG)])
        with self.assertRaises(CustodyError): capture.drain()
        self.assertEqual(len(wait_calls), 1)

    def test_native_receipt_failure_retains_matching_raw_wait_without_repoll(self):
        original = Original(); wait_calls = []; receipts = []
        def recorder(event_name, receipt):
            receipts.append((event_name, receipt))
            if event_name == "native-wait": raise OSError("native receipt unavailable")
        capture, *_ = self.make_capture(original=original,
            reader=lambda stream, size: b"", recorder=recorder,
            waitpid=lambda pid, flags: (wait_calls.append((pid, flags)) or (pid, 0)))
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        with self.assertRaises(CustodyError): capture.drain()
        self.assertIs(capture.original, original)
        self.assertEqual(capture.native_wait.raw_result, (original.pid, 0))
        self.assertEqual(capture.raw_wait_result, (original.pid, 0))
        self.assertEqual(capture.observed_returncode, 0)
        self.assertEqual(original.returncode, 0)
        self.assertEqual(len(wait_calls), 1)
        with self.assertRaises(CustodyError): capture.drain()
        self.assertEqual(len(wait_calls), 1)
        self.assertEqual([label for label, _receipt in receipts].count("native-wait"), 1)

    def test_prepolled_prereaped_and_latched_waiters_are_rejected_as_not_fresh(self):
        for mode in ("pending_polled", "terminal_polled", "latched"):
            with self.subTest(mode=mode):
                original = Original()
                wait_calls = []
                if mode == "latched":
                    def waitpid(pid, flags):
                        wait_calls.append((pid, flags))
                        raise OSError("wait preflight failed")
                else:
                    def waitpid(pid, flags):
                        wait_calls.append((pid, flags))
                        return (0, 0) if mode == "pending_polled" else (pid, 0)
                clock = Clock()
                def factory(child):
                    waiter = NativeWait(child, original_type=Original, waitpid=waitpid,
                        now_ns=clock, park=lambda _: None, recorder=lambda *args: None)
                    if mode == "latched":
                        with self.assertRaises(CustodyError): waiter.poll()
                    else:
                        self.assertEqual(waiter.poll(), None if mode == "pending_polled" else 0)
                        self.assertIsNotNone(waiter.raw_result)
                    self.assertEqual(len(wait_calls), 1)
                    return waiter
                capture, _orig, retained, _calls, selector, *_ = self.make_capture(
                    original=original, native_wait_factory=factory)
                with self.assertRaises(CustodyError): self.start(capture)
                self.assertEqual(retained, [original])
                self.assertEqual(selector.registered, {})
                self.assertIsNotNone(capture.refusal)
                self.assertEqual(str(capture.refusal), 'capture matching original wait')
                self.assertEqual(len(wait_calls), 1)
                with self.assertRaises(CustodyError): capture.drain()

    def test_actual_eof_both_streams_then_deadline_expiry_never_starts_native_wait(self):
        class MutableClock:
            value = 100
            def __call__(self): self.value += 1; return self.value
        clock = MutableClock(); wait_calls = []
        original = Original()
        def reader(stream, size):
            if stream is original.stderr:
                clock.value = 200
            return b""
        capture, *_ = self.make_capture(original=original, clock=clock,
            reader=reader, waitpid=lambda pid, flags:
                (wait_calls.append((pid, flags)) or (pid, 0)))
        self.start(capture, deadline=200)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        with self.assertRaises(CustodyError): capture.drain()
        self.assertEqual(capture.eof, {"stdout": True, "stderr": True})
        self.assertEqual(capture.selector.unregistered, [original.stdout, original.stderr])
        self.assertEqual(wait_calls, [])
        self.assertIsNone(capture.native_wait.raw_result)

    def test_popen_and_retain_keyboard_interrupts_preserve_exact_original_unknown_evidence(self):
        popen_interrupt = KeyboardInterrupt("Popen interrupted")
        unknown = []
        capture, *_ = self.make_capture(
            popen=lambda *args, **kwargs: (_ for _ in ()).throw(popen_interrupt),
            unknown=lambda original: unknown.append(original))
        with self.assertRaises(KeyboardInterrupt) as caught:
            self.start(capture)
        self.assertIs(caught.exception, popen_interrupt)
        self.assertIs(capture.acquisition_error, popen_interrupt)
        self.assertEqual(unknown, [None])
        with self.assertRaises(KeyboardInterrupt) as later: capture.drain()
        self.assertIs(later.exception, popen_interrupt)

        original = Original(); retain_interrupt = KeyboardInterrupt("retain interrupted")
        unknown = []
        capture, *_ = self.make_capture(original=original,
            unknown=lambda raw: unknown.append(raw))
        capture._retain = lambda raw: (_ for _ in ()).throw(retain_interrupt)
        with self.assertRaises(KeyboardInterrupt) as caught:
            self.start(capture)
        self.assertIs(caught.exception, retain_interrupt)
        self.assertIs(capture.original, original)
        self.assertEqual(unknown, [original])
        self.assertIs(capture.acquisition_error, retain_interrupt)

    def test_both_ready_turns_are_fair_and_native_wait_park_is_capped(self):
        original = Original(); selector = Selector(); reads = []
        stream_reads = {"stdout": 0, "stderr": 0}
        def reader(stream, size):
            label = "stdout" if stream is original.stdout else "stderr"
            reads.append(label); stream_reads[label] += 1
            return b"x" if stream_reads[label] == 1 else b""
        wait_calls = []
        capture, _orig, _retained, calls, *_ = self.make_capture(original=original, selector=selector,
            reader=reader, waitpid=lambda pid, flags:
                (wait_calls.append((pid, flags)) or ((0, 0) if len(wait_calls) == 1 else (pid, 0))))
        self.start(capture)
        selector.plan = [[event(selector, "stdout"), event(selector, "stderr")],
                         [event(selector, "stdout"), event(selector, "stderr")]]
        self.assertEqual(capture.drain(), 0)
        self.assertEqual(reads, ["stdout", "stderr", "stderr", "stdout"])
        parks = [row[1] for row in calls if isinstance(row, tuple) and row[0] == "capture-park"]
        self.assertEqual(len(parks), 1)
        self.assertTrue(0 < parks[0] <= 50/1_000_000_000)

    def test_capture_park_failure_and_selector_setup_errors_keep_original_without_retry(self):
        original = Original(); wait_calls = []
        capture, *_ = self.make_capture(original=original,
            waitpid=lambda pid, flags: (wait_calls.append(pid) or (0, 0)))
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        capture._park = lambda _delay: (_ for _ in ()).throw(OSError("capture park failed"))
        with self.assertRaises(CustodyError) as caught: capture.drain()
        self.assertEqual(wait_calls, [original.pid])
        with self.assertRaises(CustodyError) as later: capture.drain()
        self.assertIs(later.exception, caught.exception)
        self.assertEqual(wait_calls, [original.pid])

        for failure_stage in ("selector_factory", "nonblocking", "register"):
            with self.subTest(failure_stage=failure_stage):
                original = Original(); retained = []; unknown = []; popen_calls = []
                class BrokenSelector(Selector):
                    def register(self, stream, events, label):
                        if failure_stage == "register": raise OSError("register failed")
                        super().register(stream, events, label)
                selector_factory = (lambda: (_ for _ in ()).throw(OSError("selector failed"))) \
                    if failure_stage == "selector_factory" else BrokenSelector
                capture, *_ = self.make_capture(original=original, retained=retained,
                    unknown=lambda raw: unknown.append(raw), selector=BrokenSelector(),
                    nonblocking=(lambda stream: (_ for _ in ()).throw(OSError("nonblocking failed")))
                        if failure_stage == "nonblocking" else None)
                if failure_stage == "selector_factory":
                    capture._selector_factory = selector_factory
                capture._popen = lambda *a, **k: (popen_calls.append(1) or original)
                with self.assertRaises(CustodyError): self.start(capture)
                self.assertEqual(retained, [original])
                self.assertEqual(unknown, [])
                self.assertEqual(popen_calls, [1])
                with self.assertRaises(CustodyError): self.start(capture)
                self.assertEqual(popen_calls, [1])

    def test_proof_timing_is_opt_in_and_default_clock_schedule_is_unchanged(self):
        capture, *_rest, clock, waitpid, _recorder = self.make_capture()
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        self.assertEqual(capture.drain(), 0)
        self.assertEqual(clock.value, 108)
        self.assertIsNone(capture.stdout_eof_ns)
        self.assertIsNone(capture.stderr_eof_ns)
        self.assertIsNone(capture.reap_before_ns)
        self.assertIsNone(capture.reap_after_ns)
        with self.assertRaises(CustodyError): capture.proof_timing()

    def test_opted_in_eof_and_original_wait_timing_is_ordered_and_detached(self):
        for order in (("stdout", "stderr"), ("stderr", "stdout")):
            with self.subTest(order=order):
                capture, original, *_ = self.make_capture(proof_timing=True)
                self.start(capture)
                capture.selector.plan = [[event(capture.selector, order[0])],
                                         [event(capture.selector, order[1])]]
                self.assertEqual(capture.drain(), 0)
                receipt = capture.proof_timing()
                self.assertEqual(receipt["raw_wait_result"], (original.pid, 0))
                self.assertEqual(receipt["returncode"], 0)
                self.assertLess(max(receipt["stdout_eof_ns"], receipt["stderr_eof_ns"]),
                                receipt["reap_ns"])
                self.assertLessEqual(receipt["reap_ns"], receipt["reap_after_ns"])
                receipt["raw_wait_result"] = (1, 9)
                receipt["stdout_eof_ns"] = -1
                self.assertEqual(capture.proof_timing()["raw_wait_result"],
                                 (original.pid, 0))

    def test_bad_eof_sample_is_retained_as_refusal_but_still_unregisters(self):
        class BadEofClock:
            def __init__(self): self.calls = 0
            def __call__(self):
                self.calls += 1
                # Initial admission/setup and the first ready read are valid;
                # the first EOF proof sample is deliberately a bool.
                return True if self.calls == 6 else self.calls + 100
        clock = BadEofClock()
        capture, original, *_ = self.make_capture(clock=clock, proof_timing=True)
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        self.assertEqual(capture.drain(), 0)
        self.assertTrue(capture.eof["stdout"])
        self.assertIn(original.stdout, capture.selector.unregistered)
        self.assertIsNotNone(capture.timing_refusal)
        with self.assertRaises(CustodyError): capture.proof_timing()

    def test_backward_or_ordinary_exception_eof_clock_does_not_poison_capture_clock(self):
        for failure in ("backward", "exception"):
            with self.subTest(failure=failure):
                capture_box = []; observed_last = []
                class RejectOneEofSample:
                    def __init__(self): self.calls = 0
                    def __call__(self):
                        self.calls += 1
                        if self.calls == 6:
                            if failure == "exception": raise OSError("optional timing unavailable")
                            return 90  # Below the preceding required sample (105).
                        if self.calls == 7:
                            observed_last.append(capture_box[0]._last_ns)
                        return 100 + self.calls
                clock = RejectOneEofSample(); original = Original()
                capture, *_ = self.make_capture(original=original, clock=clock,
                    proof_timing=True)
                capture_box.append(capture)
                self.start(capture)
                capture.selector.plan = [[event(capture.selector, "stdout"),
                                          event(capture.selector, "stderr")]]
                self.assertEqual(capture.drain(), 0)
                self.assertEqual(observed_last, [105])
                self.assertTrue(all(capture.eof.values()))
                self.assertEqual(capture.selector.unregistered,
                                 [original.stdout, original.stderr])
                self.assertEqual(capture.raw_wait_result, (original.pid, 0))
                self.assertIsNotNone(capture.timing_refusal)
                with self.assertRaises(CustodyError): capture.proof_timing()

    def test_unregister_failure_keeps_recorded_eof_and_never_claims_settlement(self):
        class UnregisterFailure(Selector):
            def unregister(self, stream):
                self.unregistered.append(stream)
                raise OSError("unregister failed")
        selector = UnregisterFailure(); original = Original(); waits = []
        capture, *_ = self.make_capture(original=original, selector=selector,
            proof_timing=True,
            waitpid=lambda pid, flags: (waits.append((pid, flags)) or (pid, 0)))
        self.start(capture)
        selector.plan = [[event(selector, "stdout")]]
        with self.assertRaises(CustodyError): capture.drain()
        self.assertTrue(capture.eof["stdout"])
        self.assertIsNotNone(capture.stdout_eof_ns)
        self.assertEqual(selector.unregistered, [original.stdout])
        self.assertEqual(waits, [])
        with self.assertRaises(CustodyError): capture.proof_timing()

    def test_eof_clock_keyboard_interrupt_preserves_eof_without_unregister_or_wait(self):
        interrupt = KeyboardInterrupt("EOF timestamp interrupted")
        class InterruptClock:
            def __init__(self): self.calls = 0
            def __call__(self):
                self.calls += 1
                if self.calls == 6: raise interrupt
                return self.calls + 100
        clock = InterruptClock(); waits = []
        capture, original, *_ = self.make_capture(clock=clock, proof_timing=True,
            waitpid=lambda pid, flags: (waits.append((pid, flags)) or (pid, 0)))
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout")]]
        with self.assertRaises(KeyboardInterrupt) as caught: capture.drain()
        self.assertIs(caught.exception, interrupt)
        self.assertTrue(capture.eof["stdout"])
        self.assertNotIn(original.stdout, capture.selector.unregistered)
        self.assertEqual(waits, [])
        self.assertEqual(capture.captured["stdout"], b"")

    def test_would_block_does_not_record_eof_and_terminal_samples_bracket_only_reap(self):
        original = Original(); reads = {original.stdout: [BlockingIOError(), b""] ,
                                         original.stderr: [None, b""]}
        def reader(stream, _size):
            value = reads[stream].pop(0)
            if isinstance(value, BaseException): raise value
            return value
        capture_box = []
        results = iter(((0, 0), (original.pid, 0)))
        def waitpid(pid, flags):
            result = next(results)
            if capture_box:
                observed.append((result, capture_box[0].reap_before_ns,
                                 capture_box[0].reap_after_ns))
            return result
        observed = []
        capture, *_ = self.make_capture(original=original, reader=reader,
            proof_timing=True, waitpid=waitpid)
        capture_box.append(capture)
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")],
                                 [event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        self.assertEqual(capture.drain(), 0)
        receipt = capture.proof_timing()
        self.assertEqual(receipt["raw_wait_result"], (original.pid, 0))
        self.assertEqual(capture.raw_wait_result, (original.pid, 0))
        self.assertEqual(observed[0], ((0, 0), None, None))
        self.assertEqual(observed[1][0], (original.pid, 0))
        self.assertEqual(observed[1][1:], (None, None))
        self.assertIsNotNone(capture.reap_before_ns)
        self.assertIsNotNone(capture.reap_after_ns)

    def test_recorder_interrupt_preserves_raw_and_skips_post_reap_clock(self):
        interrupt = KeyboardInterrupt("wait recorder interrupted")
        class PostClockGuard:
            def __init__(self): self.calls = 0
            def __call__(self):
                self.calls += 1
                if self.calls > 9: raise AssertionError("unexpected post-reap clock")
                return self.calls + 100
        clock = PostClockGuard(); original = Original()
        def recorder(*_args): raise interrupt
        capture, *_ = self.make_capture(original=original, clock=clock,
            recorder=recorder, proof_timing=True,
            waitpid=lambda pid, flags: (pid, 0))
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        with self.assertRaises(KeyboardInterrupt) as caught: capture.drain()
        self.assertIs(caught.exception, interrupt)
        self.assertEqual(capture.raw_wait_result, (original.pid, 0))
        self.assertEqual(capture.observed_returncode, 0)
        self.assertIsNotNone(capture.reap_before_ns)
        self.assertIsNone(capture.reap_after_ns)
        self.assertEqual(clock.calls, 9)

    def test_late_terminal_after_sample_is_preserved_but_does_not_settle(self):
        clock = Clock(); original = Original()
        def waitpid(pid, flags):
            clock.value = 2_000
            return pid, 0
        capture, *_ = self.make_capture(original=original, clock=clock,
            proof_timing=True, waitpid=waitpid)
        self.start(capture, deadline=1_000)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        with self.assertRaises(CustodyError): capture.drain()
        self.assertEqual(capture.raw_wait_result, (original.pid, 0))
        self.assertGreater(capture.reap_after_ns, 1_000)
        self.assertFalse(capture.settled)
        with self.assertRaises(CustodyError): capture.proof_timing()

    def test_equal_reap_boundary_and_public_timestamp_tampering_refuse(self):
        class EqualBoundaryClock:
            def __init__(self): self.values = iter((1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 10))
            def __call__(self): return next(self.values)
        capture, *_ = self.make_capture(clock=EqualBoundaryClock(), proof_timing=True)
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout")],
                                 [event(capture.selector, "stderr")]]
        self.assertEqual(capture.drain(), 0)
        with self.assertRaises(CustodyError): capture.proof_timing()

        capture, *_ = self.make_capture(proof_timing=True)
        self.start(capture)
        capture.selector.plan = [[event(capture.selector, "stdout"),
                                  event(capture.selector, "stderr")]]
        capture.drain()
        capture.stdout_eof_ns += 1
        with self.assertRaises(CustodyError): capture.proof_timing()


if __name__ == "__main__":
    unittest.main()
