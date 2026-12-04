"""Fake-only tests for metadata identity joined to owned original receipts."""

import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.held_writer_owned_metadata_identity import (
    MetadataKernelObservation,
    OwnedMetadataIdentityTransport,
)
from d16_runtime.pid_trace_host import Refusal
BOOT = "01234567-89ab-cdef-0123-456789abcdef"


class Pipe:
    def __init__(self, fd):
        self.fd = fd

    def fileno(self):
        return self.fd

    def close(self):
        pass


class Process:
    def __init__(self, pid):
        self.pid = pid
        self.stdin = None
        self.stdout = Pipe(pid * 10 + 1)
        self.stderr = Pipe(pid * 10 + 2)
        self.returncode = None


class Selector:
    def __init__(self):
        self.registered = {}

    def register(self, stream, _events, data):
        self.registered[stream] = SimpleNamespace(fileobj=stream, data=data)

    def unregister(self, stream):
        self.registered.pop(stream)

    def select(self, _timeout):
        return [(entry, 1) for entry in tuple(self.registered.values())]


class OwnedMetadataIdentityTests(unittest.TestCase):
    def make_transport(self, *, query, waitpid=None, popen=None, kind=None, reader=None):
        events = []
        native_waits = []

        def wait_factory(child):
            def recorded_wait(pid, flags):
                events.append(("waitpid", pid, flags))
                return waitpid(pid, flags) if waitpid else (pid, 0)

            waiter = NativeWait(
                child,
                original_type=Process,
                waitpid=recorded_wait,
                now_ns=lambda: 1000,
                park=lambda _seconds: None,
                recorder=lambda *_: None,
            )
            native_waits.append(waiter)
            return waiter

        counter = iter(range(1000, 100_000))
        spawn = popen or (lambda *_args, **_kwargs: Process(610))
        transport = OwnedMetadataIdentityTransport(
            {"cwd": "/scratch", "env": {}, "metadata_argv": [("/bin/fake",)]},
            metadata_query=lambda child: (events.append(("query", child.pid)), query(child))[1],
            expected_parent_pid=41,
            expected_boot=BOOT,
            prereap_kind=kind,
            popen=spawn,
            selector_factory=lambda: Selector(),
            clock=lambda: 1.0,
            reader=reader or (lambda *_: BlockingIOError()),
            set_blocking=lambda *_: None,
            writer=lambda _fd, data: len(data),
            pause=lambda _seconds: None,
            journal=lambda _row: None,
            raw_sink=None,
            now_ns=lambda: next(counter),
            native_wait_factory=wait_factory,
        )
        return transport, events, native_waits

    @staticmethod
    def observation(pid, **changes):
        fields = dict(pid=pid, parent_pid=41, uid=503, boot=BOOT,
                      birth_sec=123, birth_usec=456, kind="live", status=1)
        if "pid_value" in changes:
            changes = dict(changes)
            changes["pid"] = changes.pop("pid_value")
        fields.update(changes)
        return MetadataKernelObservation(**fields)

    def start(self, transport, child=None, role="metadata_1"):
        child = child or Process(610)
        transport.popen = lambda *_args, **_kwargs: child
        transport._start(role, ("/bin/fake",))
        return child

    def test_exact_identity_query_precedes_native_wait_and_is_not_repeated_while_pending(self):
        child = Process(610)
        pending_then_exit = iter(((0, 0), (610, 0)))
        transport, events, _ = self.make_transport(
            query=lambda original: self.observation(original.pid),
            waitpid=lambda *_: next(pending_then_exit),
        )
        self.start(transport, child)

        self.assertIsNone(transport.waits()["metadata_1"])
        self.assertEqual(transport.waits()["metadata_1"], 0)
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual(events[0], ("query", child.pid))
        self.assertEqual([event[0] for event in events].count("query"), 1)
        self.assertEqual([event[0] for event in events].count("waitpid"), 2)
        self.assertEqual(receipt["metadata_identity"]["identity"]["pid"], child.pid)
        self.assertEqual(receipt["raw_wait"], (child.pid, 0))
        self.assertEqual(receipt["returncode"], 0)

    def test_wrong_identity_facts_are_adverse_but_preserve_the_exact_raw_wait(self):
        wrong_rows = (
            {"pid_value": 611}, {"parent_pid": 42},
            {"boot": "11234567-89ab-cdef-0123-456789abcdef"},
            {"uid": 502}, {"status": 5}, {"birth_sec": 0},
            {"birth_usec": 1_000_000},
        )
        for changes in wrong_rows:
            with self.subTest(changes=changes):
                child = Process(610)
                transport, _events, _waiters = self.make_transport(
                    query=lambda original, delta=changes: self.observation(original.pid, **delta)
                )
                self.start(transport, child)
                self.assertEqual(transport.waits()["metadata_1"], 0)
                receipt = transport.receipts()["roles"]["metadata_1"]
                identity = receipt["metadata_identity"]
                self.assertIsNone(identity["identity"])
                self.assertEqual(identity["refusal"]["reason"], "metadata_identity_record_mismatch"
                                 if "pid_value" in changes or "parent_pid" in changes
                                 or "boot" in changes or "uid" in changes
                                 or "birth_sec" in changes or "birth_usec" in changes
                                 else "metadata_identity_record_kind")
                self.assertEqual(receipt["raw_wait"], (610, 0))
                self.assertIn("metadata_identity_unavailable", receipt["uncertainty"])

    def test_prereap_zombie_identity_requires_explicitly_admitted_kind(self):
        for admitted, expected_identity in ((None, False), ("zombie", True)):
            with self.subTest(admitted=admitted):
                transport, _events, _waiters = self.make_transport(
                    query=lambda child: self.observation(child.pid, kind="zombie", status=5),
                    kind=admitted,
                )
                self.start(transport)
                transport.waits()
                identity = transport.receipts()["roles"]["metadata_1"]["metadata_identity"]
                self.assertEqual(identity["identity"] is not None, expected_identity)

    def test_ordinary_query_error_keeps_original_wait_collection_available(self):
        child = Process(610)
        transport, events, _waiters = self.make_transport(
            query=lambda _child: (_ for _ in ()).throw(OSError("query unavailable"))
        )
        self.start(transport, child)

        self.assertEqual(transport.waits()["metadata_1"], 0)
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual([event[0] for event in events].count("query"), 1)
        self.assertEqual(receipt["raw_wait"], (610, 0))
        self.assertEqual(receipt["metadata_identity"]["refusal"]["type"], "OSError")
        self.assertIsNone(receipt["metadata_identity"]["identity"])

    def test_identity_join_keeps_raw_wait_and_each_pipe_eof_as_distinct_facts(self):
        child = Process(610)
        transport, _events, _waiters = self.make_transport(
            query=lambda original: self.observation(original.pid),
            reader=lambda *_: b"",
        )
        self.start(transport, child)

        transport.waits()
        transport._read("metadata_1", "stdout", child.stdout)
        transport._read("metadata_1", "stderr", child.stderr)
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual(receipt["raw_wait"], (610, 0))
        self.assertEqual(receipt["metadata_identity"]["identity"]["pid"], 610)
        self.assertEqual(receipt["eof"], {"stdout": True, "stderr": True})
        self.assertIn("stdout", receipt["eof_ns"])
        self.assertIn("stderr", receipt["eof_ns"])

    def test_query_that_consumes_owned_wait_is_uncertain_and_never_polled_again(self):
        child = Process(610)
        calls = []
        transport, events, waiters = self.make_transport(
            query=lambda original: (waiters[0].poll(), self.observation(original.pid))[1]
        )
        self.start(transport, child)
        waiter = transport.retained_waiters["metadata_1"]
        waiter._waitpid = lambda pid, flags: (calls.append((pid, flags)) or (pid, 0))

        self.assertIsNone(transport.waits()["metadata_1"])
        self.assertEqual(calls, [(610, 1)])
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertIn("metadata_identity_unavailable", receipt["uncertainty"])
        self.assertIsNone(receipt["raw_wait"])
        self.assertEqual([event[0] for event in events].count("query"), 1)

    def test_reentrant_original_wait_cannot_poll_until_identity_query_returns(self):
        child = Process(610)
        holder = {}
        attempts = []

        def query(original):
            attempts.append("query-enter")
            try:
                holder["transport"]._original_wait(original)
            except Refusal:
                attempts.append("reentrant-refused")
            attempts.append("query-return")
            return self.observation(original.pid)

        transport, events, _waiters = self.make_transport(query=query)
        holder["transport"] = transport
        self.start(transport, child)

        self.assertEqual(transport.waits()["metadata_1"], 0)
        self.assertEqual(attempts, ["query-enter", "reentrant-refused", "query-return"])
        self.assertEqual([event[0] for event in events].count("waitpid"), 1)
        self.assertEqual(events.index(("query", child.pid)), 0)

    def test_identity_callback_binding_replacement_refuses_without_poll_or_retry(self):
        for changed_field in ("retained_originals", "retained_waiters"):
            with self.subTest(changed_field=changed_field):
                child = Process(610)
                holder = {}
                queries = []

                def query(original):
                    queries.append(original.pid)
                    transport = holder["transport"]
                    if changed_field == "retained_originals":
                        transport.retained_originals["metadata_1"] = Process(611)
                    else:
                        transport.retained_waiters["metadata_1"] = NativeWait(
                            original,
                            original_type=Process,
                            waitpid=lambda *_: self.fail("replacement waiter must not be polled"),
                            now_ns=lambda: 1000,
                            park=lambda _seconds: None,
                            recorder=lambda *_: None,
                        )
                    return self.observation(original.pid)

                transport, events, _waiters = self.make_transport(query=query)
                holder["transport"] = transport
                self.start(transport, child)

                for _attempt in range(2):
                    with self.assertRaises(Refusal):
                        transport._original_wait(child)

                receipt = transport.receipts()["roles"]["metadata_1"]["metadata_identity"]
                self.assertEqual(queries, [child.pid])
                self.assertEqual(receipt["observation"]["pid"], child.pid)
                self.assertEqual(receipt["refusal"]["type"], "Refusal")
                self.assertEqual(receipt["refusal"]["reason"], "collector_original_binding_changed")
                self.assertEqual([event[0] for event in events].count("waitpid"), 0)

    def test_malformed_boot_and_parent_pins_are_rejected_at_configuration(self):
        for parent, boot in ((2**31, BOOT), (41, BOOT.upper()), (41, "not-a-uuid")):
            with self.subTest(parent=parent, boot=boot):
                with self.assertRaises(Refusal):
                    OwnedMetadataIdentityTransport(
                        {"cwd": "/scratch", "env": {}},
                        metadata_query=lambda _child: None,
                        expected_parent_pid=parent,
                        expected_boot=boot,
                        popen=lambda *_args, **_kwargs: None,
                        selector_factory=lambda: Selector(),
                        clock=lambda: 1.0,
                        reader=lambda *_: BlockingIOError(),
                        set_blocking=lambda *_: None,
                        writer=lambda _fd, data: len(data),
                        pause=lambda _seconds: None,
                        journal=lambda _row: None,
                        raw_sink=None,
                        now_ns=lambda: 1000,
                        native_wait_factory=lambda _child: None,
                    )

    def test_interruption_latches_without_fallback_wait_and_trace_never_queries(self):
        child = Process(610)
        queries = []
        transport, _events, _waiters = self.make_transport(
            query=lambda original: (queries.append(original.pid), (_ for _ in ()).throw(KeyboardInterrupt()))[1]
        )
        self.start(transport, child)

        first = transport.waits()
        second = transport.waits()
        self.assertIsNone(first["metadata_1"])
        self.assertIsNone(second["metadata_1"])
        self.assertEqual(queries, [610])
        self.assertTrue(transport.receipts()["metadata_identity_interrupted"])
        self.assertIsNone(transport.receipts()["roles"]["metadata_1"]["raw_wait"])

        trace_transport, trace_events, _ = self.make_transport(
            query=lambda original: (queries.append(original.pid), self.observation(original.pid))[1]
        )
        trace_child = Process(620)
        self.start(trace_transport, trace_child, role="trace")
        trace_transport.waits()
        self.assertNotIn(("query", trace_child.pid), trace_events)


if __name__ == "__main__":
    unittest.main()
