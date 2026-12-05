"""Fake-only custody tests for the original inner child transport."""

import os
import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_inner_child import (
    CaptureBinding, ChildObservation, InnerChild, Launch, Ports,
)
from d16_runtime.held_writer_lane import BoundLock, FileIdentity, LaneBinding, OriginalWait
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.held_writer_owned_transport import OwnedCapture
from d16_runtime.held_writer_owner_handoff import (
    AuthResult, Classification, Context, Envelope, Handoff, InnerSpec,
    OwnedStatus, Ports as HandoffPorts,
)
from d16_runtime.held_writer_owner_session import (
    KernelIdentity, OwnerSample, Terminal, lane_process_identity,
)
from d16_runtime.policy import CustodyError


PACKET = "a" * 64
NONCE = "b" * 32
BOOT = "boot-1234"
LABEL = "Harflow-UID503"
EXECUTABLE = "/scratch/held-inner"


class Original:
    def __init__(self, pid):
        self.pid = pid
        self.stdin, self.stdout, self.stderr = object(), object(), object()
        self.returncode = None


class Selector:
    def __init__(self):
        self.registered = {}

    def register(self, stream, _events, label):
        self.registered[label] = stream

    def unregister(self, stream):
        for label, current in tuple(self.registered.items()):
            if current is stream:
                del self.registered[label]

    def select(self, _timeout):
        return [(SimpleNamespace(fileobj=stream, data=label), 1)
                for label, stream in tuple(self.registered.items())]


class Clock:
    def __init__(self):
        self.value = 100
        self.fail_next = False

    def __call__(self):
        self.value += 1
        if self.fail_next:
            self.fail_next = False
            return -1
        return self.value


class Fixture:
    def __init__(self, *, euid=503, parent=None, status=1, observe_error=None,
                 raw_status=0, missing_eof=False, missing_eof_timing=False,
                 context_binding=None, child_pid=202, child_birth=(2345, 678901)):
        self.context = Context(object() if context_binding is None else context_binding)
        self.terminal = Terminal(42, 50, 60)
        self.outer_identity = KernelIdentity(101, 90, 503, 1234, 567890, BOOT)
        self.outer = OwnerSample(self.terminal, self.outer_identity)
        self.binding = LaneBinding(PACKET, NONCE,
            lane_process_identity(self.outer_identity), FileIdentity(1, 2),
            FileIdentity(1, 3), b"label=Harflow-UID503\n")
        self.lock = BoundLock(self.binding, object(), object())
        stage_one = b"original stage one"
        self.envelope = Envelope(self.context, stage_one)
        original_auth = object()
        owned = OwnedStatus(original_auth, 0, object(), self.context)
        self.auth = AuthResult(self.context, Classification.ACCEPTED, owned)
        self.spec = InnerSpec(self.context, self.auth, self.envelope)
        self.handoff = Handoff(HandoffPorts(*([lambda *a, **k: None] * 17)), self.context)
        self.handoff.authentication = self.auth
        self.child_pid, self.child_birth = child_pid, child_birth
        self.child = Original(child_pid)
        self.clock = Clock()
        self.raw_status = raw_status
        self.missing_eof = missing_eof
        self.missing_eof_timing = missing_eof_timing
        self.bad_eof_clock_set = False
        self.selector = Selector()
        self.spawn_args = []
        self.reads = []
        self.waits = []
        self.capture_value = None
        self.observe_error = observe_error
        child_parent = self.outer_identity.pid if parent is None else parent
        self.child_observation = ChildObservation(
            KernelIdentity(self.child.pid, child_parent, 503, *child_birth, BOOT),
            EXECUTABLE, self.terminal.group, self.terminal.session, status, euid)

    def capture(self, guard):
        original = self.child

        def popen(argv, **kwargs):
            self.spawn_args.append((argv, kwargs))
            return original

        def wait_factory(value):
            return NativeWait(value, original_type=Original,
                waitpid=lambda pid, flags: (self.waits.append((pid, flags)) or (pid, self.raw_status)),
                now_ns=self.clock, park=lambda _delay: None, recorder=lambda *_: None)

        capture = OwnedCapture(
            popen=popen, original_type=Original, retain=lambda _value: None,
            unknown_acquisition=lambda _value: None,
            native_wait_factory=wait_factory, selector_factory=lambda: self.selector,
            set_nonblocking=lambda _stream: None,
            raw_read=self.read,
            now_ns=self.clock, park=lambda _delay: None, pipe_token=object(),
            max_stream_bytes=4096, read_size=1024, selection_quantum_ns=50,
            proof_timing=True)
        self.capture_value = capture
        return CaptureBinding(capture, guard, "monotonic")

    def read(self, stream, _size):
        self.reads.append(stream)
        if self.missing_eof and stream is self.child.stdout:
            return None
        if (self.missing_eof_timing and stream is self.child.stdout
                and not self.bad_eof_clock_set):
            self.bad_eof_clock_set = True
            self.clock.fail_next = True
        return b""

    def make_child(self, *, extra_ports=None, **observed):
        self.child_observation = ChildObservation(
            KernelIdentity(self.child.pid,
                self.outer_identity.pid if observed.get("parent") is None else observed["parent"],
                503, *self.child_birth, BOOT), EXECUTABLE, self.terminal.group,
            self.terminal.session, observed.get("status", 1), observed.get("euid", 503))

        def observe(original):
            self.assert_original = original
            if self.observe_error is not None:
                raise self.observe_error
            return self.child_observation

        ports = Ports(
            terminal=lambda: self.terminal,
            observe=observe,
            build_argv=lambda encoded: (EXECUTABLE, "--inner", encoded),
            capture_factory=self.capture,
        )
        if extra_ports:
            ports = Ports(**{**ports.__dict__, **extra_ports})
        return InnerChild(spec=self.spec, authentication=self.auth,
            context=self.context, outer=self.outer, registered_boot=BOOT,
            label=LABEL, packet=PACKET, nonce=NONCE, guard=self.handoff,
            ports=ports, launch=Launch("/scratch", (("LC_ALL", "C"),)),
            expected_executable=EXECUTABLE, deadline_ns=10_000,
            clock_domain="monotonic")


class InnerChildTests(unittest.TestCase):
    def test_start_uses_bound_lock_and_inherited_terminal_with_closed_capture_arguments(self):
        f = Fixture()
        child = f.make_child()
        identity = child.start(f.lock)
        self.assertEqual((identity.pid, identity.uid, identity.boot), (202, 503, BOOT))
        self.assertIs(child.capture.original, f.child)
        self.assertIs(f.assert_original, f.child)
        argv, kwargs = f.spawn_args[0]
        self.assertEqual(argv[:2], (EXECUTABLE, "--inner"))
        self.assertIs(argv[-1], child.encoded)
        self.assertEqual(kwargs, dict(cwd="/scratch", env={"LC_ALL": "C"},
            stdin=None, stdout=child.capture._pipe,
            stderr=child.capture._pipe, close_fds=True,
            pass_fds=(), bufsize=0, restore_signals=True))
        self.assertEqual((child.capture._caps, child.capture._proof_timing),
                         ({"stdout": 112, "stderr": 4096}, True))

    def test_wait_requires_exact_issued_identity_and_is_one_use(self):
        f = Fixture()
        child = f.make_child()
        issued = child.start(f.lock)
        with self.assertRaises(CustodyError):
            child.wait_original(type(issued)(issued.pid, issued.uid, issued.start, issued.boot))
        self.assertFalse(child.capture._drained)
        self.assertEqual(f.waits, [])
        with self.assertRaises(CustodyError):
            child.wait_original(issued)
        self.assertEqual(f.waits, [])

    def test_identity_mismatch_after_spawn_retains_child_and_never_drains(self):
        for values in ({"euid": 502}, {"parent": 999}, {"status": 0}):
            with self.subTest(values=values):
                f = Fixture()
                child = f.make_child(**values)
                with self.assertRaises(CustodyError):
                    child.start(f.lock)
                self.assertIs(child.capture.original, f.child)
                self.assertFalse(child.capture._drained)
                with self.assertRaises(CustodyError):
                    child.start(f.lock)

    def test_zombie_identity_cannot_project_code_82_or_consume_native_wait(self):
        f = Fixture(status=5, raw_status=82 << 8)
        child = f.make_child(status=5)
        with self.assertRaises(CustodyError):
            child.start(f.lock)
        self.assertIs(child.capture.original, f.child)
        self.assertFalse(child.capture._drained)
        self.assertEqual(child.child_observation.status, 5)
        self.assertIsNone(child.capture.raw_wait_result)
        self.assertIsNone(child.original_wait)
        self.assertIsNone(child.observation)
        self.assertEqual(f.waits, [])

    def test_interrupted_observation_preserves_acquired_original_and_latches_guard(self):
        interruption = KeyboardInterrupt("sample interrupted")
        f = Fixture(observe_error=interruption)
        child = f.make_child()
        with self.assertRaises(KeyboardInterrupt) as raised:
            child.start(f.lock)
        self.assertIs(raised.exception, interruption)
        self.assertIs(child.capture.original, f.child)
        self.assertIs(child.guard.interruption, interruption)
        with self.assertRaises(KeyboardInterrupt) as repeated:
            child.start(f.lock)
        self.assertIs(repeated.exception, interruption)

    def test_previously_latched_interruption_reaches_no_provider_and_cannot_retry(self):
        f = Fixture()
        calls = []
        child = f.make_child(extra_ports={
            "terminal": lambda: calls.append("terminal"),
            "observe": lambda _original: calls.append("observe"),
            "build_argv": lambda _encoded: calls.append("argv"),
            "capture_factory": lambda _guard: calls.append("capture"),
        })
        interruption = KeyboardInterrupt("already interrupted")
        f.handoff.interruption = interruption
        for _attempt in range(2):
            with self.assertRaises(KeyboardInterrupt) as raised:
                child.start(f.lock)
            self.assertIs(raised.exception, interruption)
        self.assertEqual(calls, [])
        self.assertEqual(f.spawn_args, [])
        self.assertEqual(f.waits, [])

    def test_changed_terminal_identity_refuses_before_spawn_observe_or_wait(self):
        for field in ("fd0_device", "group", "session"):
            with self.subTest(field=field):
                f = Fixture()
                calls = []
                values = dict(fd0_device=f.terminal.fd0_device,
                              group=f.terminal.group, session=f.terminal.session)
                values[field] += 1
                changed = Terminal(**values)
                child = f.make_child(extra_ports={
                    "terminal": lambda: (calls.append("terminal") or changed),
                    "observe": lambda _original: calls.append("observe"),
                })
                for _attempt in range(2):
                    with self.assertRaises(CustodyError):
                        child.start(f.lock)
                self.assertEqual(calls, ["terminal"])
                self.assertEqual(f.spawn_args, [])
                self.assertEqual(f.waits, [])
                self.assertIsNone(child.capture.original)

    def test_successful_drain_returns_original_wait_and_transport_only(self):
        f = Fixture()
        child = f.make_child()
        issued = child.start(f.lock)
        wait = child.wait_original(issued)
        self.assertIs(wait.identity, issued)
        self.assertEqual(wait.raw_status, 0)
        self.assertEqual(f.waits, [(202, os.WNOHANG)])
        self.assertEqual(child.observation.stdout, b"")
        self.assertEqual(child.observation.stderr, b"")
        self.assertEqual(child.observation.clock_domain, "monotonic")
        self.assertLess(child.observation.stdout_eof_ns, child.observation.reap_ns)
        self.assertLess(child.observation.stderr_eof_ns, child.observation.reap_ns)
        self.assertEqual(child.decoded_returncode, 0)

    def test_raw_82_wait_is_preserved_only_after_positive_identity_dual_eof_and_timing(self):
        f = Fixture(raw_status=82 << 8)
        child = f.make_child()
        issued = child.start(f.lock)
        wait = child.wait_original(issued)
        self.assertEqual(wait.raw_status, 82 << 8)
        self.assertEqual(child.decoded_returncode, 82)
        self.assertEqual(f.capture_value.eof, {"stdout": True, "stderr": True})
        self.assertIsNotNone(f.capture_value.stdout_eof_ns)
        self.assertIsNotNone(f.capture_value.stderr_eof_ns)
        self.assertIsNotNone(f.capture_value.raw_wait_result)
        self.assertIsNotNone(child.observation)

    def test_deadline_with_known_child_and_missing_eof_cannot_create_a_wait(self):
        f = Fixture(missing_eof=True)
        child = f.make_child()
        issued = child.start(f.lock)
        with self.assertRaises(CustodyError):
            child.wait_original(issued)
        self.assertIs(child.capture.original, f.child)
        self.assertTrue(child.capture._drained)
        self.assertTrue(child.capture.eof["stderr"])
        self.assertFalse(child.capture.eof["stdout"])
        self.assertIsNone(child.capture.raw_wait_result)
        self.assertEqual(f.waits, [])
        self.assertIsNone(child.original_wait)

    def test_raw_82_with_missing_eof_timestamp_is_adverse_after_original_reap(self):
        f = Fixture(raw_status=82 << 8, missing_eof_timing=True)
        child = f.make_child()
        issued = child.start(f.lock)
        with self.assertRaises(CustodyError):
            child.wait_original(issued)
        self.assertEqual(child.capture.raw_wait_result, (202, 82 << 8))
        self.assertEqual(child.capture.returncode, 82)
        self.assertEqual(child.capture.eof, {"stdout": True, "stderr": True})
        self.assertIsNone(child.capture.stdout_eof_ns)
        self.assertIsNotNone(child.capture.stderr_eof_ns)
        self.assertIsNone(child.original_wait)
        self.assertIsNone(child.observation)

    def test_nonempty_stderr_is_adverse_after_wait_and_keeps_raw_custody(self):
        f = Fixture()
        child = f.make_child()
        issued = child.start(f.lock)
        # Replace only the injected byte reader before drain to model child stderr.
        emitted = []
        def read(stream, _size):
            if stream is child.capture.original.stderr and not emitted:
                emitted.append(True)
                return b"warning\n"
            return b""
        child.capture._read = read
        with self.assertRaises(CustodyError):
            child.wait_original(issued)
        self.assertEqual(child.original_wait, OriginalWait(issued, 0))
        self.assertEqual(bytes(child.capture.captured["stderr"]), b"warning\n")
        self.assertIsNotNone(child.observation)
        self.assertEqual(child.observation.stderr, b"warning\n")

    def test_provenance_and_lock_refuse_before_capture_factory(self):
        f = Fixture()
        calls = []
        child = f.make_child(extra_ports={"capture_factory": lambda guard: (calls.append(guard))})
        bad_auth = AuthResult(f.context, Classification.REFUSED, f.auth.status)
        child.authentication = bad_auth
        with self.assertRaises(CustodyError):
            child.start(f.lock)
        self.assertEqual(calls, [])

        f = Fixture()
        calls = []
        child = f.make_child(extra_ports={"capture_factory": lambda guard: calls.append(guard)})
        with self.assertRaises(CustodyError):
            child.start(object())
        self.assertEqual(calls, [])


if __name__ == "__main__":
    unittest.main()
