"""Explicit original-collector bridge to the pure held-row comparison."""
from copy import deepcopy
from dataclasses import dataclass, replace
from datetime import datetime, timedelta, timezone

from .held_writer_collector import Collector
from .held_writer_collector_original_receipts import OriginalReceiptTransport
from .held_writer_host_connect import HostConnect
from .held_writer_trace_row import ClockPoint, HeldInputs, OriginalCapture, adopt
from .policy import CustodyError


def require(value, reason):
    if not value:
        raise CustodyError('held trace binding: '+reason)


@dataclass(frozen=True)
class PairCompletion:
    """Source-owned record of a successful pair: exact objects plus a deep snapshot."""
    capture: object
    inputs: object
    proof: object
    before: object
    after: object
    snapshot: tuple


class HeldTraceBinding:
    """Opt in before acquiring actors; all clock/native authority is injected.

    The caller independently verifies the tracer image digest before supplying
    it. This bridge adds no image-verification or process authority.
    """
    def __init__(self, *, wall_reader, tracer_sha256):
        require(callable(wall_reader), 'wall reader')
        require(type(tracer_sha256) is str and len(tracer_sha256) == 64
                and all(c in '0123456789abcdef' for c in tracer_sha256), 'tracer pin')
        self.wall_reader, self.tracer_sha256 = wall_reader, tracer_sha256
        self.host = self.collector = None
        self.before = self.after = self.proof = self.capture = self.inputs = None
        self.completion = None
        self.pair_attempted = False
        self.start_attempted = self.finish_attempted = False
        self.fresh_attempted = self.fresh_accepted = False

    def bind(self, host):
        require(self.host is None and type(host) is HostConnect, 'single exact host')
        require(not host.selector_used and host.collector is None, 'unused collector')
        self.host = host
        self.guard, self.now_ns = host.guard, host.now_ns
        self.original_ports = host.ports()
        self._ports = self.original_ports
        return self

    def _fresh(self, *args):
        require(not self.fresh_attempted, 'fresh one-shot')
        self.fresh_attempted = True
        self._binding()
        accepted = self.guard.call(self._ports.fresh_gate, *args)
        self._binding()
        require(accepted is True, 'positive original fresh gate')
        self.before = self._clock()
        self.fresh_accepted = True
        return True

    def _start(self, *args):
        require(not self.start_attempted, 'start one-shot')
        self.start_attempted = True
        self._binding()
        require(self.fresh_accepted is True and type(self.before) is ClockPoint,
                'positive captured fresh gate')
        result = self.guard.call(self._ports.collector_start, *args)
        self._binding()
        self.collector = self.host.collector
        return result

    def _finish(self, *args):
        require(not self.finish_attempted, 'finish one-shot')
        self.finish_attempted = True
        self._binding()
        require(self.collector is self.host.collector, 'finish original collector')
        result = self.guard.call(self._ports.collector_finish, *args)
        self._binding()
        self.after = self._clock()
        return result

    def _binding(self):
        require(self.host is not None and self.host.guard is self.guard
                and self.host.now_ns is self.now_ns
                and self.original_ports is self._ports
                and self._ports.now_ns is self.now_ns, 'host binding changed')
        self.guard.check()

    def _clock(self):
        self._binding()
        before = self.now_ns()
        value = self.guard.call(self.wall_reader)
        after = self.now_ns()
        self._binding()
        require(type(value) is tuple and len(value) == 2
                and all(type(v) is int for v in value), 'wall observation')
        wall, offset = value
        local = datetime(1970, 1, 1, tzinfo=timezone.utc)+timedelta(
            microseconds=wall+offset*1_000_000)
        return ClockPoint(before//1000, wall, (after+999)//1000,
                          local.date().isoformat(), offset)

    def ports(self):
        self._binding()
        return replace(self.original_ports, fresh_gate=self._fresh,
                       collector_start=self._start,
                       collector_finish=self._finish, pair=self.pair)

    def _capture(self):
        collector = self.collector
        require(collector is self.host.collector and type(collector) is Collector,
                'same original collector')
        trace = collector.trace
        require(type(trace) is OriginalReceiptTransport, 'original receipt transport')
        require(collector.bound is True and collector.settled is True,
                'settled bound collector')
        require(not trace.events and all(row['wait'] is not None
                and all(row['eof'].values()) for row in trace.registry.values()),
                'settled trace originals')
        trace._check('trace')
        receipt = trace.receipts()
        require(receipt['acquisition_unknown'] is False and not receipt['wait_uncertain']
                and receipt['loss'] is None, 'original uncertainty')
        raw = receipt['roles']['trace']
        record = trace.registry['trace']
        require(not raw['uncertainty'] and raw['eof'] == {'stdout': True, 'stderr': True}
                and record['pid'] == raw['pid'] and tuple(raw['argv']) == record['argv']
                and record['wait'] == raw['returncode'], 'original agreement')
        for original, registered in ((raw['wait_ns'], record['wait_ns']),
                *((raw['eof_ns'][name], record['eof_ns'][name])
                  for name in ('stdout', 'stderr'))):
            require(type(original) is int and type(registered) is int
                    and collector.start_ns <= original <= registered
                    < collector.ready_ns+60_000_000_000, 'original event ordering')
        return OriginalCapture(bytes(trace.raw['trace_stdout']),
            bytes(trace.raw['trace_stderr']), raw['pid'], tuple(raw['argv']),
            raw['raw_wait'], raw['returncode'], raw['wait_ns'],
            raw['eof_ns']['stdout'], raw['eof_ns']['stderr'],
            tuple(deepcopy(collector.chain)), self.tracer_sha256,
            trace.loss, trace.journal_failed)

    def pair(self, ready, start, eof, close_start, close_end, pre, post):
        require(not self.pair_attempted, 'pair one-shot')
        self.pair_attempted = True
        host = self.host
        self._binding()
        require(self.start_attempted and self.finish_attempted
                and type(self.before) is ClockPoint and type(self.after) is ClockPoint,
                'captured clock bookends')
        require(len(host.samples) == 2, 'original samples')
        require(host.samples[0][0] is pre and host.samples[1][0] is post,
                'exact checkpoint projections')
        snapshot = host.keeper.snapshot
        require(snapshot.close_started_ns == close_start
                and snapshot.close_completed_ns == close_end, 'actual close bounds')
        require(start == self.collector.start_ns and ready == self.collector.ready_ns,
                'actual collector bounds')
        self.capture = self._capture()
        record = self.collector.trace.registry['trace']
        require(eof == max(record['eof_ns']['stdout'], record['eof_ns']['stderr']),
                'registered EOF bound')
        comparison = self.guard.call(self._ports.pair, ready, start, eof,
            close_start, close_end, pre, post)
        self.inputs = HeldInputs(deepcopy(host.sampling.sampler.pinned),
            deepcopy(host.samples[0][1]), deepcopy(host.samples[1][1]), ready,
            start, close_start, close_end, self.before, self.after,
            host.supervisor_identity['pid'], self.tracer_sha256)
        proof = self.guard.call(adopt, self.capture, self.inputs)
        require(proof.checkpoints.pre == pre and proof.checkpoints.post == post,
                'recomputed checkpoint agreement')
        self._binding()
        self.proof = proof
        objects = (self.capture, self.inputs, proof, self.before, self.after)
        self.completion = PairCompletion(*objects, deepcopy(objects))
        return comparison
