"""Fake-only tests for metadata identity joined to owned original receipts."""

import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.held_writer_owned_metadata_identity import (
    CENSUS_ARGV,
    CensusObservation,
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
        self.args = None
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
    def make_transport(self, *, query, waitpid=None, popen=None, kind=None, reader=None,
                       census_query=None, config_argv=("/bin/fake",)):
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
        spawn = popen or (lambda argv, **_kwargs: self.process_for_argv(argv))
        transport = OwnedMetadataIdentityTransport(
            {"cwd": "/scratch", "env": {}, "metadata_argv": [tuple(config_argv)]},
            metadata_query=lambda child: (events.append(("query", child.pid)), query(child))[1],
            expected_parent_pid=41,
            expected_boot=BOOT,
            prereap_kind=kind,
            census_query=census_query,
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
    def process_for_argv(argv):
        child = Process(610)
        child.args = tuple(argv)
        return child

    @staticmethod
    def observation(pid, **changes):
        fields = dict(pid=pid, parent_pid=41, uid=503, boot=BOOT,
                      birth_sec=123, birth_usec=456, kind="live", status=1)
        if "pid_value" in changes:
            changes = dict(changes)
            changes["pid"] = changes.pop("pid_value")
        fields.update(changes)
        return MetadataKernelObservation(**fields)

    def start(self, transport, child=None, role="metadata_1", argv=("/bin/fake",)):
        child = child or Process(610)
        transport.popen = lambda *_args, **_kwargs: child
        child.args = tuple(argv)
        transport._start(role, argv)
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

    def test_opt_in_census_emits_split_typed_receipt_before_owned_wait(self):
        calls = []
        census_row = CensusObservation(610, 41, 503, 0, BOOT, 123, 456,
                                       "live", 2)
        transport, events, _waiters = self.make_transport(
            query=lambda child: (calls.append(("metadata", child.pid)),
                                 self.observation(child.pid))[1],
            census_query=lambda child: (events.append(("census", child.pid)),
                                        calls.append(("census", child.pid)),
                                        census_row)[2],
            config_argv=CENSUS_ARGV,
            reader=lambda *_: b"",
        )
        child = self.start(transport, argv=CENSUS_ARGV)

        transport.waits()
        transport._read("metadata_1", "stdout", child.stdout)
        transport._read("metadata_1", "stderr", child.stderr)
        receipt = transport.receipts()["roles"]["metadata_1"]
        identity = receipt["census_identity"]["identity"]
        self.assertEqual(calls, [("census", child.pid)])
        self.assertEqual(identity, dict(pid=610, parent_pid=41, real_uid=503,
                                        effective_uid=0, boot=BOOT,
                                        birth_sec=123, birth_usec=456,
                                        kind="live", status=2),
                         receipt["census_identity"])
        self.assertEqual(receipt["raw_wait"], (610, 0))
        self.assertEqual(receipt["eof"], {"stdout": True, "stderr": True})
        self.assertLess(events.index(("census", child.pid)),
                        next(i for i, event in enumerate(events)
                             if event[0] == "waitpid"))

    def test_opt_in_census_rejects_unsupported_or_mutated_argv_without_fallback(self):
        calls = []
        transport, _events, waiters = self.make_transport(
            query=lambda child: (calls.append(("metadata", child.pid)),
                                 self.observation(child.pid))[1],
            census_query=lambda child: (calls.append(("census", child.pid)),
                                        CensusObservation(610, 41, 503, 0, BOOT,
                                                          123, 456, "live", 2))[1],
            config_argv=CENSUS_ARGV,
        )
        with self.assertRaises(Refusal):
            transport._start("metadata_1", ("/bin/ps", "-p", "610"))
        self.assertEqual(calls, [])
        self.assertEqual(waiters, [])

        transport, _events, _waiters = self.make_transport(
            query=lambda child: (calls.append(("metadata", child.pid)),
                                 self.observation(child.pid))[1],
            census_query=lambda child: (calls.append(("census", child.pid)),
                                        CensusObservation(610, 41, 503, 0, BOOT,
                                                          123, 456, "live", 2))[1],
            config_argv=CENSUS_ARGV,
        )
        child = self.start(transport, argv=CENSUS_ARGV)
        child.args = ("/bin/ps", "-p", str(child.pid))
        transport.waits()
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual(calls, [])
        self.assertIsNone(receipt["census_identity"]["identity"])
        self.assertEqual(receipt["census_identity"]["refusal"]["reason"],
                         "census_identity_argv_changed")
        self.assertEqual(receipt["raw_wait"], (610, 0))

    def test_census_transport_rejects_status_uid_shape_and_binding_drift(self):
        invalid = (
            CensusObservation(610, 41, 503, 0, BOOT, 123, 456, "live", 1),
            CensusObservation(610, 41, 503, 0, BOOT, 123, 456, "live", 4),
            CensusObservation(610, 41, 503, 0, BOOT, 123, 456, "live", 5),
            CensusObservation(610, 41, 503, 0, BOOT, 123, 456,
                              "census-prereap", 2),
            CensusObservation(610, 41, 0, 0, BOOT, 123, 456, "live", 2),
            CensusObservation(610, 41, 503, 503, BOOT, 123, 456, "live", 2),
            self.observation(610),
        )
        for row in invalid:
            with self.subTest(row=row):
                calls = []
                transport, _events, _waiters = self.make_transport(
                    query=lambda child: (calls.append("metadata"),
                                         self.observation(child.pid))[1],
                    census_query=lambda _child: (calls.append("census"), row)[1],
                    config_argv=CENSUS_ARGV,
                )
                self.start(transport, argv=CENSUS_ARGV)
                transport.waits()
                receipt = transport.receipts()["roles"]["metadata_1"]
                self.assertEqual(calls, ["census"])
                self.assertIsNone(receipt["census_identity"]["identity"])
                self.assertEqual(receipt["raw_wait"], (610, 0))
                self.assertIn("metadata_identity_unavailable", receipt["uncertainty"])

        calls = []
        transport, _events, _waiters = self.make_transport(
            query=lambda child: (calls.append("metadata"),
                                 self.observation(child.pid))[1],
            census_query=lambda child: (calls.append("census"),
                                        CensusObservation(610, 41, 503, 0,
                                                          BOOT, 123, 456,
                                                          "live", 2))[1],
            config_argv=CENSUS_ARGV,
        )
        transport._census_query = lambda _child: None
        with self.assertRaisesRegex(Refusal, "census_identity_port_changed"):
            self.start(transport, argv=CENSUS_ARGV)
        self.assertEqual(calls, [])

        for mutation, expected_reason in (
            (lambda t: setattr(t, "_census_query", lambda _child: None),
             "census_identity_argv_changed"),
            (lambda t: t.registry["metadata_1"].__setitem__("argv", ("/bin/ps", "-p")),
             "census_identity_argv_changed"),
            (lambda t: t._receipts["metadata_1"].__setitem__("argv", ["/bin/ps", "-p"]),
             "census_identity_argv_changed"),
        ):
            calls = []
            transport, _events, _waiters = self.make_transport(
                query=lambda child: (calls.append("metadata"),
                                     self.observation(child.pid))[1],
                census_query=lambda child: (calls.append("census"),
                                            CensusObservation(610, 41, 503, 0,
                                                              BOOT, 123, 456,
                                                              "live", 2))[1],
                config_argv=CENSUS_ARGV,
            )
            self.start(transport, argv=CENSUS_ARGV)
            mutation(transport)
            transport.waits()
            receipt = transport.receipts()["roles"]["metadata_1"]
            self.assertEqual(calls, [])
            self.assertEqual(receipt["census_identity"]["refusal"]["reason"],
                             expected_reason)
            self.assertEqual(receipt["raw_wait"], (610, 0))


if __name__ == "__main__":
    unittest.main()
