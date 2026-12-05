"""Injected-only tests for the collector's original pending-wait witness."""

import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_collector import BindingTurn, PendingWitness
from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_observer import PS
from d16_runtime.policy import CustodyError
from test_d16_held_writer_committed_collector_capture import (
    BOOT, LEAF_TRACER, ROOT_TRACER, SUPERVISOR, CollectorFixture,
)


def chain_rows():
    return [
        dict(pid=SUPERVISOR, ppid=1, uid=503, path='/usr/bin/python3.13',
             birth=[100, 1], boot=BOOT, alive=True),
        dict(pid=ROOT_TRACER, ppid=SUPERVISOR, uid=0, path='/usr/bin/sudo',
             birth=[30_000+ROOT_TRACER, 2], boot=BOOT, alive=True),
        dict(pid=LEAF_TRACER, ppid=ROOT_TRACER, uid=0, path='/usr/bin/fs_usage',
             birth=[30_000+LEAF_TRACER, 2], boot=BOOT, alive=True),
    ]


def bind_fixture(testcase, *, witness_fault=None):
    fixture = CollectorFixture()
    fixture.capture()
    collector = fixture.collector
    waiter = fixture.trace.retained_waiters['trace']
    record = fixture.trace.registry['trace']
    receipt = fixture.trace._receipts['trace']
    child = fixture.trace.retained_originals['trace']

    # Return the originally captured trace child to the pre-reap state represented
    # by this deterministic injected fixture. The normal NativeWait API then
    # observes exactly one (0, 0) response before Collector.bind.
    record['wait'] = None
    child.returncode = None
    waiter._status = None
    waiter.raw_result = None
    receipt.update(raw_wait=None, returncode=None, wait_ns=None, uncertainty=[])
    wait_calls = []
    waiter._waitpid = lambda pid, flags: (wait_calls.append((pid, flags)) or (0, 0))
    testcase.assertIsNone(waiter.poll())
    testcase.assertEqual(waiter.raw_result, (0, 0))

    rows = chain_rows()
    final_rows = [dict(pid=1, ppid=0, uid=0, path='/sbin/launchd',
                       birth=[1, 0], boot=BOOT, alive=True)]
    collector.bound = False
    collector.chain = []
    collector.candidates = []
    collector.binding_attempts = 0
    collector.admission = {'supervisor': rows[0], 'boot': BOOT}
    collector.start_ns = max(collector.ready_ns, collector.ns_clock.last)
    collector.start_post_ns = collector.start_ns

    def census(io, deadline):
        io.metadata(PS, deadline)
        return final_rows if collector.bound else rows

    def identity(_io, row, _deadline):
        return dict(row)

    def record_identity(_io, row, _deadline):
        return dict(row)

    def chain_identity(row, _source_rows, deadline, *, allow_growth):
        collector.metadata(PS, deadline)
        return dict(row)

    collector.observer = SimpleNamespace(_census=census, _identity=identity,
                                         _record=record_identity)
    collector._chain_identity = chain_identity
    if witness_fault == 'missing':
        receipt['raw_wait'] = (child.pid, 0)
    elif witness_fault == 'uncertain':
        waiter._waitpid = lambda pid, flags: (_ for _ in ()).throw(ChildProcessError('ECHILD'))
        with testcase.assertRaises(CustodyError) as caught:
            fixture.trace.original_waiter(child)
        testcase.assertEqual(str(caught.exception), 'native wait refused')
        testcase.assertEqual(waiter.native_error,
                             {'type': 'ChildProcessError', 'errno': None})
    observed = []
    original_pending = collector._pending_witness

    def measured_pending():
        before = (len(wait_calls), collector.ns_clock.last)
        value = original_pending()
        testcase.assertEqual((len(wait_calls), collector.ns_clock.last), before)
        observed.append(value)
        return value

    collector._pending_witness = measured_pending
    return fixture, collector, waiter, record, receipt, child, wait_calls, observed


class CollectorCustodyWitnessTests(unittest.TestCase):
    def test_bind_records_exact_pending_original_and_bounded_serial_candidate_window(self):
        fixture, collector, waiter, _record, _receipt, child, waits, observed = bind_fixture(self)

        bound = collector.bind(100.0)

        self.assertEqual([row['pid'] for row in bound], [ROOT_TRACER, LEAF_TRACER])
        self.assertEqual(len(collector.binding_turns), 1)
        turn = collector.binding_turns[0]
        self.assertIs(type(turn), BindingTurn)
        self.assertEqual(turn.outcome, 'accepted')
        self.assertEqual(turn.pending, PendingWitness(child.pid, (0, 0)))
        self.assertEqual(turn.first_serial, 5)
        self.assertEqual(turn.last_serial, fixture.meta.metadata_serial)
        self.assertEqual(turn.last_serial, 10)
        self.assertLessEqual(turn.first_serial, turn.last_serial)
        self.assertEqual((turn.candidate_start, turn.candidate_end), (0, 2))
        self.assertEqual(len(observed), 1)
        self.assertEqual(observed[0], turn.pending)
        self.assertIs(waiter.original, child)
        self.assertEqual(waiter.raw_result, (0, 0))
        self.assertGreater(len(waits), 1)  # Ordinary bind servicing polled; witness itself did not.

    def test_missing_or_uncertain_original_witness_refuses_binding(self):
        for fault, reason in (('missing', 'pending_original_witness'),
                              ('uncertain', 'pending_original_witness')):
            with self.subTest(fault=fault):
                _fixture, collector, _waiter, _record, _receipt, _child, _waits, observed = bind_fixture(
                    self, witness_fault=fault)
                with self.assertRaisesRegex(Refusal, reason):
                    collector.bind(100.0)
                turn = collector.binding_turns[-1]
                self.assertEqual(turn.outcome, 'refused')
                self.assertIsNone(turn.pending)
                self.assertEqual(observed, [])
                self.assertTrue(any('pending_original_witness' in item
                                    for item in turn.diagnostics))

    def test_trace_sink_and_read_health_diagnostics_alone_do_not_reject_pending(self):
        fixture, collector, _waiter, _record, _receipt, _child, _waits, observed = bind_fixture(self)
        fixture.trace.loss = 'raw_sink_failed'
        fixture.trace.trace_sink_error = {'type': 'OSError', 'message': 'injected sink failure'}
        fixture.trace.drain_failed_trace_sink = True

        bound = collector.bind(100.0)

        self.assertEqual([row['pid'] for row in bound], [ROOT_TRACER, LEAF_TRACER])
        self.assertEqual(len(observed), 1)
        self.assertIsNotNone(observed[0])
        fixture.trace.waits = lambda: {}
        collector.observer._census = lambda _io, _deadline: [
            dict(pid=1, ppid=0, uid=0, path='/sbin/launchd', birth=[1, 0], boot=BOOT, alive=True)]
        collector.meta.custody_settled = lambda: True
        collector.clock = lambda: 1.0
        self.assertFalse(collector.finalize(100.0))
        self.assertEqual(collector.final_acceptance.trace_loss, 'raw_sink_failed')
        self.assertFalse(collector.final_acceptance.capture_failed)

    def test_finalize_records_actual_final_clock_prior_diagnostics_and_serials(self):
        fixture, collector, waiter, record, _receipt, child, waits, _observed = bind_fixture(self)
        collector.bind(100.0)
        waiter._waitpid = lambda pid, flags: (waits.append((pid, flags)) or (pid, 0))
        self.assertEqual(fixture.trace.waits()['trace'], 0)
        self.assertIs(waiter.original, child)
        self.assertEqual(record['wait'], 0)
        collector._diagnostic('prior-binding-diagnostic')

        clocks = []
        read_clock = collector.clock
        collector.clock = lambda: (clocks.append(read_clock()) or clocks[-1])
        settled = collector.finalize(100.0)

        acceptance = collector.final_acceptance
        self.assertTrue(settled)
        self.assertEqual(acceptance.first_serial, 11)
        self.assertEqual(acceptance.last_serial, fixture.meta.metadata_serial)
        self.assertEqual(acceptance.last_serial, 11)
        self.assertEqual(acceptance.clock, clocks[-1])
        self.assertEqual(acceptance.deadline, 100.0)
        self.assertTrue(acceptance.metadata_settled)
        self.assertTrue(acceptance.settled)
        self.assertEqual(acceptance.diagnostics[-1], 'prior-binding-diagnostic')
        self.assertIsNone(acceptance.trace_loss)
        self.assertIsNone(acceptance.metadata_loss)
        self.assertIsNone(acceptance.clock_error)

    def test_pending_witness_rejects_replaced_original_waiter_callback(self):
        _fixture, collector, _waiter, _record, _receipt, _child, _waits, _observed = bind_fixture(self)
        collector.trace._waiter_bindings['trace'] = object()
        with self.assertRaisesRegex(Refusal, 'collector_pending_original_witness'):
            collector._pending_witness()

    def test_pending_witness_rejects_wrong_original_waiter_callbacks_without_calling_them(self):
        fixture, collector, waiter, _record, _receipt, _child, _waits, _observed = bind_fixture(self)
        other = CollectorFixture()
        other.capture()
        calls = []
        replacements = (
            lambda: (calls.append('forged') or None),
            other.trace.original_waiter,
        )
        for callback in replacements:
            with self.subTest(callback=callback):
                collector.trace.original_waiter = callback
                self.assertEqual(waiter.raw_result, (0, 0))
                with self.assertRaisesRegex(Refusal,
                                            'collector_pending_original_witness'):
                    collector._pending_witness()
        self.assertEqual(calls, [])
        self.assertIsNot(collector.trace.original_waiter.__self__, fixture.trace)

    def test_legacy_unselected_collector_keeps_existing_path_without_witness_records(self):
        from test_d16_held_writer_collector import CollectorTests

        legacy = CollectorTests()
        legacy.setUp()
        legacy.prepare_trace()
        rows = legacy.bindable_chain()
        legacy.observer.censuses = [rows, rows]

        self.assertEqual(legacy.collector.bind(104.0), rows[1:])
        self.assertFalse(hasattr(legacy.collector, 'binding_turns'))
        self.assertFalse(hasattr(legacy.collector, 'final_acceptance'))

        record = legacy.trace.registry['trace']
        record.update(wait=0, eof={'stdout': True, 'stderr': True})
        record['eof_ns'] = {'stdout': legacy.now_ns(), 'stderr': legacy.now_ns()}
        record['wait_ns'] = legacy.now_ns()
        legacy.observer.rows = [{'pid': 1, 'ppid': 0, 'uid': 0}]
        self.assertTrue(legacy.collector.finalize(200.0))
        self.assertFalse(hasattr(legacy.collector, 'final_acceptance'))


if __name__ == '__main__':
    unittest.main()
