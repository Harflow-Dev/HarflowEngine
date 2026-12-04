"""Mock-only tests for one-use collector noncreation facts."""

import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_collector import CapturedTransport, Collector
from d16_runtime.held_writer_collector_no_creation import NoCreation
from d16_runtime.held_writer_supervisor import Supervisor
from d16_runtime.policy import CustodyError
import test_d16_held_writer_host_connect as host_test_module


BOOT = "12345678-1234-1234-1234-123456789abc"
NONCE = "a" * 32
ATTEMPT = "c" * 32


class NoCreationTests(unittest.TestCase):
    """Exercise receipt validation with synthetic retained objects only."""

    def _context(self, *, attempted=False):
        host = host_test_module.HostConnectTests().make_host()
        supervisor = Supervisor(host.ports(), spec_path="/scratch/spec",
            expected_parent={"pid": 1}, expected_boot=BOOT,
            expected_groups={"gid": 503}, nonce=NONCE)
        receipt = NoCreation(supervisor, host, attempt=ATTEMPT)

        original = SimpleNamespace(pid=77, stdin=object(), stdout=object(), stderr=object())
        keeper = SimpleNamespace(child=original)
        pipes = (original.stdin, original.stdout, original.stderr)
        supervisor.original = host.original = original
        supervisor.keeper = host.keeper = keeper
        supervisor.pipes = pipes
        supervisor.used = True
        supervisor.attempted = attempted
        if attempted:
            clock = host.now_ns
            def transport():
                return CapturedTransport({"cwd": "/scratch", "env": {}},
                    popen=lambda *_args, **_kwargs: self.fail("unexpected acquisition"),
                    selector_factory=lambda: SimpleNamespace(select=lambda _timeout: ()),
                    clock=lambda: 1.0, reader=lambda _fd, _count: b"",
                    set_blocking=lambda *_args: None, writer=lambda *_args: 0,
                    pause=lambda _delay: None, journal=lambda _row: None,
                    raw_sink=None, original_waiter=lambda _child: None, now_ns=clock)
            collector = Collector(trace_io=transport(), metadata_io=transport(),
                observer=SimpleNamespace(reader=None, inventory_reader=None),
                clock=lambda: 1.0, now_ns=clock, journal=lambda _row: None)
            host.selector_used = True
            host.collector = collector
            host.factory_returns["collector"] = collector
        outcome = supervisor._outcome("adverse_settled")
        return receipt, supervisor, host, outcome

    def test_exact_unselected_outcome_produces_no_selection_receipt_once(self):
        receipt, _supervisor, _host, outcome = self._context()
        result = receipt.produce(outcome)
        self.assertEqual(result.route, "no_selection")
        self.assertEqual(result.attempt, ATTEMPT)
        self.assertEqual(result.nonce, NONCE)
        self.assertEqual(result.boot, BOOT)
        self.assertFalse(result.collector_attempted)
        with self.assertRaises(CustodyError):
            receipt.produce(outcome)

    def test_exact_selected_but_uncreated_collector_produces_pre_acquisition_receipt(self):
        receipt, _supervisor, _host, outcome = self._context(attempted=True)
        result = receipt.produce(outcome)
        self.assertEqual(result.route, "pre_acquisition")
        self.assertEqual(result.attempt, ATTEMPT)
        self.assertTrue(result.collector_attempted)

    def test_equal_but_copied_outcome_is_not_the_supervisors_returned_outcome(self):
        receipt, _supervisor, _host, outcome = self._context()
        copied = type(outcome)(outcome.kind, outcome.reasons, outcome.original,
            outcome.pipes, outcome.keeper, outcome.collector_attempted,
            outcome.evidence_deadline_ns)
        with self.assertRaises(CustodyError):
            receipt.produce(copied)

    def test_replaced_host_port_is_rejected_without_invoking_it(self):
        receipt, _supervisor, host, outcome = self._context()
        calls = []
        host.collector_start = lambda *_args: calls.append("called")
        with self.assertRaises(CustodyError):
            receipt.produce(outcome)
        self.assertEqual(calls, [])

    def test_attempted_selector_without_exact_factory_return_is_rejected(self):
        receipt, supervisor, host, outcome = self._context()
        supervisor.attempted = True
        outcome = supervisor._outcome("adverse_settled")
        host.selector_used = True
        host.collector = None
        host.factory_returns.pop("collector", None)
        with self.assertRaises(CustodyError):
            receipt.produce(outcome)

    def test_sticky_transport_state_is_not_erased_by_empty_registry(self):
        receipt, _supervisor, host, outcome = self._context(attempted=True)
        host.collector.trace.loss = "prior_acquisition_unknown"
        self.assertFalse(host.collector.trace.registry)
        with self.assertRaises(CustodyError):
            receipt.produce(outcome)

    def test_creation_attempt_flag_refuses_otherwise_empty_collector(self):
        receipt, _supervisor, host, outcome = self._context(attempted=True)
        host.collector.creation_attempted = True
        self.assertFalse(host.collector.trace.registry)
        with self.assertRaises(CustodyError):
            receipt.produce(outcome)

    def test_guarded_selection_interruption_refuses_receipt(self):
        receipt, _supervisor, host, outcome = self._context(attempted=True)
        host.guard.original = KeyboardInterrupt("selection interrupted")
        with self.assertRaises(CustodyError):
            receipt.produce(outcome)
        self.assertTrue(host.selector_used)
        self.assertIsNotNone(host.collector)

    def test_invalid_attempt_pins_are_rejected_before_binding(self):
        host = host_test_module.HostConnectTests().make_host()
        supervisor = Supervisor(host.ports(), spec_path="/scratch/spec",
            expected_parent={"pid": 1}, expected_boot=BOOT,
            expected_groups={"gid": 503}, nonce=NONCE)
        for attempt in ("", "C" * 32, "short", None):
            with self.subTest(attempt=attempt):
                with self.assertRaises(CustodyError):
                    NoCreation(supervisor, host, attempt=attempt)

    def test_produce_calls_no_effect_callbacks(self):
        callback_calls = []
        host = host_test_module.HostConnectTests().make_host(
            spawn_factory=lambda *_args: callback_calls.append("spawn"),
            recorder=lambda *_args: callback_calls.append("recorder"),
            park=lambda *_args: callback_calls.append("park"))
        supervisor = Supervisor(host.ports(), spec_path="/scratch/spec",
            expected_parent={"pid": 1}, expected_boot=BOOT,
            expected_groups={"gid": 503}, nonce=NONCE)
        receipt = NoCreation(supervisor, host, attempt=ATTEMPT)
        original = SimpleNamespace(pid=77, stdin=object(), stdout=object(), stderr=object())
        keeper = SimpleNamespace(child=original)
        supervisor.original = host.original = original
        supervisor.pipes = (original.stdin, original.stdout, original.stderr)
        supervisor.keeper = host.keeper = keeper
        supervisor.used = True
        outcome = supervisor._outcome("adverse_settled")
        receipt.produce(outcome)
        self.assertEqual(callback_calls, [])
