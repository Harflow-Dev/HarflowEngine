"""Mock-only tests for one-use collector noncreation facts."""

import unittest
from types import SimpleNamespace
from dataclasses import replace

from d16_runtime.held_writer_collector import CapturedTransport, Collector
from d16_runtime.held_writer_collector_no_creation import NoCreation
from d16_runtime.held_writer_supervisor import Supervisor
from d16_runtime.held_writer_held_trace_binding import HeldTraceBinding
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

    def _trace_context(self):
        host = host_test_module.HostConnectTests().make_host()
        binding = HeldTraceBinding(wall_reader=lambda: (0, 0),
            tracer_sha256="d" * 64).bind(host)
        active_ports = binding.ports()
        supervisor = Supervisor(active_ports, spec_path="/scratch/spec",
            expected_parent={"pid": 1}, expected_boot=BOOT,
            expected_groups={"gid": 503}, nonce=NONCE)
        receipt = NoCreation(supervisor, host, attempt=ATTEMPT,
            held_trace_binding=binding)

        original = SimpleNamespace(pid=77, stdin=object(), stdout=object(), stderr=object())
        keeper = SimpleNamespace(child=original)
        supervisor.original = host.original = original
        supervisor.keeper = host.keeper = keeper
        supervisor.pipes = (original.stdin, original.stdout, original.stderr)
        supervisor.used = True
        outcome = supervisor._outcome("adverse_settled")
        return receipt, supervisor, host, binding, outcome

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

    def test_exact_held_trace_ports_allow_genuine_no_selection_receipt(self):
        receipt, supervisor, host, binding, outcome = self._trace_context()

        result = receipt.produce(outcome)

        self.assertEqual(result.route, "no_selection")
        self.assertFalse(result.collector_attempted)
        self.assertIs(supervisor.p, receipt.ports)
        self.assertIs(binding.host, host)
        self.assertFalse(host.selector_used)

    def test_held_trace_binding_rejects_attempted_without_selected_original(self):
        receipt, supervisor, host, _binding, _outcome = self._trace_context()
        supervisor.attempted = True
        outcome = supervisor._outcome("adverse_settled")

        with self.assertRaisesRegex(CustodyError, "known_factory_return"):
            receipt.produce(outcome)
        self.assertTrue(supervisor.attempted)
        self.assertFalse(host.selector_used)
        self.assertIsNone(host.collector)

    def test_held_trace_binding_rejects_equal_replacement_ports(self):
        receipt, supervisor, _host, _binding, outcome = self._trace_context()
        supervisor.p = replace(supervisor.p)

        with self.assertRaisesRegex(CustodyError, "original_ports"):
            receipt.produce(outcome)

    def test_held_trace_binding_rejects_substituted_decorator_or_guard(self):
        receipt, supervisor, _host, _binding, outcome = self._trace_context()
        substituted = replace(supervisor.p, pair=lambda *_args: None)
        supervisor.p = receipt.ports = substituted
        with self.assertRaisesRegex(CustodyError, "exact_held_trace_port:pair"):
            receipt.produce(outcome)

        receipt, supervisor, _host, binding, outcome = self._trace_context()
        binding.guard = object()
        with self.assertRaisesRegex(CustodyError, "original_held_trace_ports"):
            receipt.produce(outcome)

    def test_held_trace_binding_rejects_replaced_base_ports_after_binding(self):
        receipt, _supervisor, _host, binding, outcome = self._trace_context()
        replacement = replace(binding._ports)
        binding._ports = replacement
        binding.original_ports = replacement

        with self.assertRaisesRegex(CustodyError, "original_held_trace_ports"):
            receipt.produce(outcome)

    def test_held_trace_binding_rejects_bad_base_or_unwrapped_ports_before_binding(self):
        cases = ("base_pair", "decorated_fresh_gate", "unwrapped_finalize", "shadowed_host")
        for case in cases:
            with self.subTest(case=case):
                host = host_test_module.HostConnectTests().make_host()
                binding = HeldTraceBinding(wall_reader=lambda: (0, 0),
                    tracer_sha256="d" * 64).bind(host)
                if case == "base_pair":
                    replacement = replace(binding.original_ports, pair=lambda *_args: None)
                    binding._ports = replacement
                    binding.original_ports = replacement
                    active = binding.ports()
                    expected = "original_checkpoint_pair"
                else:
                    active = binding.ports()
                    if case == "decorated_fresh_gate":
                        active = replace(active, fresh_gate=lambda *_args: False)
                        expected = "exact_held_trace_port:fresh_gate"
                    elif case == "unwrapped_finalize":
                        active = replace(active, collector_finalize=lambda *_args: False)
                        expected = "unchanged_held_trace_port:collector_finalize"
                    else:
                        host.collector_start = lambda *_args: None
                        active = binding.ports()
                        expected = "exact_host_port:collector_start"
                supervisor = Supervisor(active, spec_path="/scratch/spec",
                    expected_parent={"pid": 1}, expected_boot=BOOT,
                    expected_groups={"gid": 503}, nonce=NONCE)

                with self.assertRaisesRegex(CustodyError, expected):
                    NoCreation(supervisor, host, attempt=ATTEMPT,
                        held_trace_binding=binding)

    def test_exact_held_trace_binding_must_be_unused_when_no_creation_is_bound(self):
        used_flags = ("fresh_attempted", "start_attempted", "finish_attempted",
                      "pair_attempted")
        for name in used_flags:
            with self.subTest(flag=name):
                host = host_test_module.HostConnectTests().make_host()
                binding = HeldTraceBinding(wall_reader=lambda: (0, 0),
                    tracer_sha256="d" * 64).bind(host)
                binding.ports()
                setattr(binding, name, True)
                supervisor = Supervisor(binding.ports(), spec_path="/scratch/spec",
                    expected_parent={"pid": 1}, expected_boot=BOOT,
                    expected_groups={"gid": 503}, nonce=NONCE)

                with self.assertRaisesRegex(CustodyError, "unused_held_trace_binding"):
                    NoCreation(supervisor, host, attempt=ATTEMPT,
                        held_trace_binding=binding)

        used_values = ("collector", "before", "after", "proof")
        for name in used_values:
            with self.subTest(value=name):
                host = host_test_module.HostConnectTests().make_host()
                binding = HeldTraceBinding(wall_reader=lambda: (0, 0),
                    tracer_sha256="d" * 64).bind(host)
                setattr(binding, name, object())
                supervisor = Supervisor(binding.ports(), spec_path="/scratch/spec",
                    expected_parent={"pid": 1}, expected_boot=BOOT,
                    expected_groups={"gid": 503}, nonce=NONCE)

                with self.assertRaisesRegex(CustodyError, "unused_held_trace_binding"):
                    NoCreation(supervisor, host, attempt=ATTEMPT,
                        held_trace_binding=binding)
