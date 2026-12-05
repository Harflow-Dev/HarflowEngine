"""Mock-only checks for guardian-owned native wait binding and projection."""

import os
import unittest
from collections import deque
from pathlib import Path
from types import SimpleNamespace

from d16_runtime import held_guardian_host_io as host_io
from d16_runtime import held_guardian_native_wait as native
from d16_runtime.held_guardian_system import SystemEffects
from d16_runtime.held_writer_host_connect import Interruption
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime import pid_trace_kernel
from d16_runtime.policy import CustodyError


class Pipe:
    def __init__(self, fd, values=()):
        self.fd = fd
        self.values = deque(values)
        self.close_calls = 0

    def fileno(self):
        return self.fd

    def close(self):
        self.close_calls += 1


class Original:
    def __init__(self, pid, *, stdout=(b"row\n", b""), stderr=(b"",)):
        self.pid = pid
        self.stdin, self.stdout, self.stderr = (Pipe(pid * 10), Pipe(pid * 10 + 1, stdout),
                                                Pipe(pid * 10 + 2, stderr))
        self.returncode = None
        self.wait_calls = self.poll_calls = 0

    def wait(self, *args, **kwargs):
        self.wait_calls += 1
        raise AssertionError("Popen.wait fallback")

    def poll(self):
        self.poll_calls += 1
        raise AssertionError("Popen.poll fallback")


class FailingIdentityOriginal:
    def __init__(self):
        self.stdin, self.stdout, self.stderr = Pipe(10), Pipe(11), Pipe(12)

    @property
    def pid(self):
        raise RuntimeError("injected original identity failure")


class PopenFactory:
    def __init__(self, child):
        self.child = child
        self.calls = []

    def __call__(self, *args, **kwargs):
        self.calls.append((args, kwargs))
        return self.child


class OSApi:
    def __init__(self):
        self.blocking = []
        self.read_calls = []
        self.write_result = None

    def set_blocking(self, fd, enabled):
        self.blocking.append((fd, enabled))

    def read(self, fd, _cap):
        self.read_calls.append(fd)
        child = self.child
        stream = next(s for s in (child.stdout, child.stderr) if s.fd == fd)
        return stream.values.popleft()

    def write(self, _fd, data):
        return len(data) if self.write_result is None else self.write_result

    def getsid(self, pid):
        return pid


class NativeWaitFixture(unittest.TestCase):
    def setUp(self):
        self.child = Original(731)
        self.os_api = OSApi()
        self.os_api.child = self.child
        self.popen = PopenFactory(self.child)
        self.interruption = Interruption()
        self.wait_calls = []
        self.raw_waits = deque(((0, 0), (731, 0)))
        self.records = []
        self.spec = dict(base=Path("/private/case"), repo=Path("/private/case/repo"),
            observer=Path("/private/observer"), fake=Path("/private/fake"),
            ctl=Path("/private/ctl"), kernel_reader=Path("/private/kernel-reader"),
            nonce="n" * 32)
        self.effects = SystemEffects(self.spec, self, os_api=self.os_api, popen=self.popen,
            clock=lambda: 1.0, clock_ns=lambda: 1_000_000_000, pause=lambda _seconds: None,
            native_wait=self.native_config())

    def native_config(self):
        return dict(original_type=Original, waitpid=self.waitpid, now_ns=lambda: 100,
            park=lambda _seconds: None, interruption=self.interruption)

    def waitpid(self, pid, flags):
        self.wait_calls.append((pid, flags))
        if not self.raw_waits:
            raise AssertionError("unexpected extra native wait")
        return self.raw_waits.popleft()

    def record(self, event, payload, deadline):
        if getattr(self, "fail_record_event", None) == event:
            raise OSError("injected journal write failure")
        self.records.append((event, payload, deadline))

    def acquire_inventory(self):
        return host_io.Registry(self.spec, self.effects).acquire(
            host_io.INVENTORY, host_io.ENV, 20.0)


class RegistryNativeWaitTests(NativeWaitFixture):
    def test_system_effects_registry_waits_on_exact_original_after_both_read_zero_eofs(self):
        owned = self.acquire_inventory()
        self.assertIs(owned.child, self.child)
        self.assertIsNotNone(owned.native_wait)
        self.assertFalse(owned.step())  # stdout data, stderr read-zero EOF
        self.assertFalse(owned.stdout_eof)
        self.assertTrue(owned.stderr_eof)
        self.assertEqual(self.wait_calls, [])

        self.assertFalse(owned.step())  # stdout read-zero EOF, native pending poll
        self.assertTrue(owned.stdout_eof)
        self.assertEqual(self.wait_calls, [(731, os.WNOHANG)])
        self.assertTrue(owned.step())  # original reaped by exactly one later native poll
        self.assertEqual(self.wait_calls, [(731, os.WNOHANG), (731, os.WNOHANG)])
        self.assertEqual(owned.wait_result, 0)
        self.assertTrue(owned.complete)
        self.assertEqual(self.child.wait_calls, 0)
        self.assertEqual(self.child.poll_calls, 0)

        facade = owned.native_wait
        self.assertEqual(facade.poll(), 0)
        self.assertEqual(facade.wait(timeout=0), 0)
        self.assertEqual(len(self.wait_calls), 2)  # settled status is cached

    def test_registry_replacement_and_original_handle_replacement_refuse(self):
        owned = self.acquire_inventory()
        registry = owned.registry
        registry.originals[0] = SimpleNamespace(child=self.child)
        with self.assertRaisesRegex(CustodyError, "native original changed"):
            native.facade(owned).poll()

        owned = self.acquire_inventory()
        owned.child.stdout = Pipe(999)
        with self.assertRaisesRegex(CustodyError, "guardian native original changed"):
            owned.step()

    def test_replacing_bound_facade_for_same_raw_child_refuses_before_poll(self):
        owned = self.acquire_inventory()
        replacement = NativeWait(owned.child, original_type=Original,
            waitpid=self.interruption.wrap(self.waitpid),
            now_ns=self.interruption.wrap(lambda: 101),
            park=self.interruption.wrap(lambda _seconds: None),
            recorder=lambda *_args: None)
        owned.native_wait = replacement
        with self.assertRaisesRegex(CustodyError, "guardian native original changed"):
            owned.step()
        self.assertEqual(self.wait_calls, [])
        self.assertIs(owned.child, replacement.original)

    def test_raw_configuration_mutation_is_detected_before_wait(self):
        supplied = self.native_config()
        effects = SystemEffects(self.spec, self, os_api=self.os_api, popen=self.popen,
            clock=lambda: 1.0, clock_ns=lambda: 1_000_000_000, pause=lambda _seconds: None,
            native_wait=supplied)
        registry = host_io.Registry(self.spec, effects)
        with self.assertRaises(TypeError):
            registry.native_config["waitpid"] = lambda *_args: (731, 0)
        owned = registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertFalse(owned.step())
        self.assertFalse(owned.step())
        self.assertTrue(owned.step())
        self.assertEqual(self.wait_calls, [(731, os.WNOHANG), (731, os.WNOHANG)])

    def test_mutating_caller_configuration_cannot_replace_effects_wait_callback(self):
        supplied = self.native_config()
        effects = SystemEffects(self.spec, self, os_api=self.os_api, popen=self.popen,
            clock=lambda: 1.0, clock_ns=lambda: 1_000_000_000, pause=lambda _seconds: None,
            native_wait=supplied)
        supplied["waitpid"] = lambda *_args: (731, 0)
        registry = host_io.Registry(self.spec, effects)
        owned = registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertFalse(owned.step())
        self.assertFalse(owned.step())
        self.assertTrue(owned.step())
        self.assertEqual(self.wait_calls, [(731, os.WNOHANG), (731, os.WNOHANG)])

    def test_native_binding_identity_failure_keeps_child_registered(self):
        child = FailingIdentityOriginal()
        effects = SystemEffects(self.spec, self, os_api=self.os_api,
            popen=PopenFactory(child), clock=lambda: 1.0,
            clock_ns=lambda: 1_000_000_000, pause=lambda _seconds: None,
            native_wait={**self.native_config(), "original_type": FailingIdentityOriginal})
        registry = host_io.Registry(self.spec, effects)
        with self.assertRaisesRegex(RuntimeError, "original identity failure"):
            registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertEqual(len(registry.originals), 1)
        self.assertIs(registry.originals[0].child, child)
        self.assertTrue(registry.originals[0].failed)
        self.assertEqual(child.stdin.close_calls, 0)
        self.assertEqual(self.wait_calls, [])

    def test_kernel_short_or_failed_input_retains_open_original_without_wait(self):
        for outcome in (b"short", OSError("injected write error")):
            with self.subTest(outcome=type(outcome).__name__):
                self.child = Original(731)
                self.os_api.child = self.child
                self.popen = PopenFactory(self.child)
                self.os_api.write_result = (2 if isinstance(outcome, bytes) else None)
                if isinstance(outcome, OSError):
                    self.os_api.write = lambda _fd, _data: (_ for _ in ()).throw(outcome)
                else:
                    self.os_api.write = lambda _fd, data: 2
                effects = SystemEffects(self.spec, self, os_api=self.os_api, popen=self.popen,
                    clock=lambda: 1.0, clock_ns=lambda: 1_000_000_000,
                    pause=lambda _seconds: None, native_wait=self.native_config())
                registry = host_io.Registry(self.spec, effects)
                registry.candidates.add(731)
                argv = pid_trace_kernel.argv(str(self.spec["kernel_reader"]))
                expected = CustodyError if isinstance(outcome, bytes) else OSError
                with self.assertRaises(expected):
                    registry.acquire(argv, host_io.ENV, 20.0, input_data=b"731\n")
                self.assertEqual(len(registry.originals), 1)
                self.assertIs(registry.originals[0].child, self.child)
                self.assertEqual(self.child.stdin.close_calls, 0)
                self.assertEqual(self.wait_calls, [])

    def test_interrupting_active_write_latches_same_error_and_retains_open_original(self):
        error = KeyboardInterrupt("active kernel input interrupted")
        write_calls = []
        self.os_api.write = lambda _fd, _data: (write_calls.append("write")
            or (_ for _ in ()).throw(error))
        effects = SystemEffects(self.spec, self, os_api=self.os_api, popen=self.popen,
            clock=lambda: 1.0, clock_ns=lambda: 1_000_000_000,
            pause=lambda _seconds: None, native_wait=self.native_config())
        registry = host_io.Registry(self.spec, effects)
        registry.candidates.add(731)
        with self.assertRaises(KeyboardInterrupt) as caught:
            registry.acquire(pid_trace_kernel.argv(str(self.spec["kernel_reader"])),
                host_io.ENV, 20.0, input_data=b"731\n")
        owned = registry.originals[0]
        self.assertIs(caught.exception, error)
        self.assertIs(self.interruption.original, error)
        self.assertIs(owned.child, self.child)
        self.assertTrue(owned.input_unresolved)
        self.assertEqual(write_calls, ["write"])
        self.assertEqual(self.child.stdin.close_calls, 0)
        self.assertEqual(self.wait_calls, [])
        self.assertEqual(self.os_api.read_calls, [])
        spawned = len(self.popen.calls)
        with self.assertRaises(KeyboardInterrupt) as later:
            registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertIs(later.exception, error)
        self.assertEqual(len(self.popen.calls), spawned)
        self.assertEqual(self.child.stdin.close_calls, 0)
        self.assertEqual(self.wait_calls, [])
        self.assertEqual(self.os_api.read_calls, [])

    def test_interrupting_active_close_latches_same_error_and_blocks_later_work(self):
        error = KeyboardInterrupt("active original close interrupted")
        close_calls = []
        self.child.stdin.close = lambda: (close_calls.append("close")
            or (_ for _ in ()).throw(error))
        effects = SystemEffects(self.spec, self, os_api=self.os_api, popen=self.popen,
            clock=lambda: 1.0, clock_ns=lambda: 1_000_000_000,
            pause=lambda _seconds: None, native_wait=self.native_config())
        registry = host_io.Registry(self.spec, effects)
        with self.assertRaises(KeyboardInterrupt) as caught:
            registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        owned = registry.originals[0]
        self.assertIs(caught.exception, error)
        self.assertIs(self.interruption.original, error)
        self.assertIs(owned.child, self.child)
        self.assertEqual(close_calls, ["close"])
        self.assertEqual(self.wait_calls, [])
        self.assertEqual(self.os_api.read_calls, [])
        spawned = len(self.popen.calls)
        with self.assertRaises(KeyboardInterrupt) as later:
            owned.step()
        self.assertIs(later.exception, error)
        with self.assertRaises(KeyboardInterrupt) as acquisition:
            registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertIs(acquisition.exception, error)
        self.assertEqual(len(self.popen.calls), spawned)
        self.assertEqual(close_calls, ["close"])
        self.assertEqual(self.wait_calls, [])
        self.assertEqual(self.os_api.read_calls, [])

    def test_interrupting_active_native_wait_latches_same_error_without_more_io(self):
        error = KeyboardInterrupt("active native wait interrupted")
        wait_calls = []
        def interrupted_wait(pid, flags):
            wait_calls.append((pid, flags))
            raise error
        self.waitpid = interrupted_wait
        effects = SystemEffects(self.spec, self, os_api=self.os_api, popen=self.popen,
            clock=lambda: 1.0, clock_ns=lambda: 1_000_000_000,
            pause=lambda _seconds: None, native_wait=self.native_config())
        registry = host_io.Registry(self.spec, effects)
        owned = registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertFalse(owned.step())
        with self.assertRaises(KeyboardInterrupt) as caught:
            owned.step()
        self.assertIs(caught.exception, error)
        self.assertIs(self.interruption.original, error)
        self.assertIs(owned.child, self.child)
        self.assertEqual(wait_calls, [(731, os.WNOHANG)])
        self.assertEqual(self.child.stdout.close_calls, 1)
        self.assertEqual(self.child.stderr.close_calls, 1)
        read_count, close_count, spawn_count = (len(self.os_api.read_calls),
            self.child.stdin.close_calls + self.child.stdout.close_calls + self.child.stderr.close_calls,
            len(self.popen.calls))
        with self.assertRaises(KeyboardInterrupt) as later:
            owned.step()
        self.assertIs(later.exception, error)
        with self.assertRaises(KeyboardInterrupt) as acquisition:
            registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertIs(acquisition.exception, error)
        self.assertEqual(wait_calls, [(731, os.WNOHANG)])
        self.assertEqual(len(self.os_api.read_calls), read_count)
        self.assertEqual(self.child.stdin.close_calls + self.child.stdout.close_calls
                         + self.child.stderr.close_calls, close_count)
        self.assertEqual(len(self.popen.calls), spawn_count)

    def test_dispatcher_original_uses_injected_native_wait(self):
        argv, env = host_io.dispatcher(self.spec)
        registry = host_io.Registry(self.spec, self.effects)
        owned = registry.acquire(argv, env, 20.0, kind="dispatcher")
        self.assertFalse(owned.step())
        self.assertFalse(owned.step())
        self.assertTrue(owned.step())
        self.assertEqual(self.wait_calls, [(731, os.WNOHANG), (731, os.WNOHANG)])
        self.assertEqual(self.child.wait_calls, 0)
        self.assertTrue(owned.complete)

    def test_journal_failure_does_not_erase_known_raw_wait_and_eofs(self):
        owned = self.acquire_inventory()
        self.assertFalse(owned.step())
        self.assertFalse(owned.step())
        self.assertTrue(owned.step())
        self.assertTrue(owned.complete)
        self.fail_record_event = "owned-result"
        with self.assertRaisesRegex(OSError, "journal write failure"):
            host_io.record_owned(owned, 20.0)
        facts = host_io.owned_facts(owned)["native_wait"]
        self.assertTrue(owned.complete)
        self.assertEqual(facts["raw_result"], (731, 0))
        self.assertEqual(facts["returncode"], 0)
        self.assertEqual(set(facts["events"]), {"native-wait"})
        self.assertTrue(owned.stdout_eof and owned.stderr_eof)

    def test_invalid_raw_wait_is_retained_as_refusal_without_fallback(self):
        self.raw_waits = deque(((0, 1),))
        owned = self.acquire_inventory()
        self.assertFalse(owned.step())
        with self.assertRaises(CustodyError):
            owned.step()
        facts = host_io.native.facts(owned)
        self.assertEqual(facts["raw_result"], (0, 1))
        self.assertTrue(facts["refused"])
        self.assertEqual(self.child.wait_calls, 0)

    def test_falsey_non_bytes_read_is_not_eof(self):
        owned = self.acquire_inventory()
        owned.child.stdout.values = deque((None,))
        with self.assertRaisesRegex(CustodyError, "nonbinary read"):
            owned.step()
        self.assertFalse(owned.stdout_eof)
        self.assertEqual(self.child.wait_calls, 0)
        self.assertEqual(self.wait_calls, [])
        self.assertIsNone(owned.native_wait.raw_result)


if __name__ == "__main__":
    unittest.main()
