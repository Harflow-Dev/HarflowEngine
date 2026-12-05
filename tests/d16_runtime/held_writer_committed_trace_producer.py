"""Export completed original held-trace observations without new operations."""
from copy import deepcopy

from .held_writer_held_trace_binding import HeldTraceBinding, PairCompletion
from .held_writer_host_connect import HostConnect, pair
from .held_writer_supervisor import Supervisor, Outcome
from .held_writer_trace_row import HeldInputs, RowProof
from .held_writer_committed_sampler_producer import _method
from .held_writer_committed_collector_producer import produce_witness
from .held_writer_committed_sample_capture import digest
from .held_writer_committed_trace_wire import CLOSE_BOUND_NS, encode, require
from .policy import CustodyError


def _actors(binding, supervisor, outcome):
    require(type(binding) is HeldTraceBinding and type(supervisor) is Supervisor
            and type(outcome) is Outcome, 'exact_types')
    require(supervisor._returned_outcome is outcome, 'returned_outcome')
    require(outcome.kind == 'confirmed', 'confirmed_outcome')
    host, collector = binding.host, binding.collector
    require(type(host) is HostConnect and host.collector is collector, 'host_collector')
    require(supervisor.original is host.original is outcome.original, 'original_identity')
    require(supervisor.keeper is host.keeper is outcome.keeper, 'keeper_identity')
    require(supervisor.p.now_ns is binding.now_ns is host.now_ns, 'clock_identity')
    require(binding.guard is host.guard and binding.original_ports is binding._ports,
            'guard_and_ports')
    for name, function in (('fresh_gate', HeldTraceBinding._fresh),
            ('collector_start', HeldTraceBinding._start),
            ('collector_finish', HeldTraceBinding._finish), ('pair', HeldTraceBinding.pair)):
        require(_method(getattr(supervisor.p, name), binding, function), 'trace_role_port')
    for name in ('spawn', 'keeper_factory', 'ready', 'sample', 'collector_finalize',
                 'sampler_settled', 'final_receipt', 'observe_keeper'):
        require(_method(getattr(supervisor.p, name), host, getattr(HostConnect, name))
                and _method(getattr(binding.original_ports, name), host,
                            getattr(HostConnect, name)), 'host_role_port')
    return host, collector


def _completion(binding, host):
    done = binding.completion
    require(type(done) is PairCompletion, 'pair_completion')
    objects = (binding.capture, binding.inputs, binding.proof, binding.before, binding.after)
    recorded = (done.capture, done.inputs, done.proof, done.before, done.after)
    require(all(x is y for x, y in zip(objects, recorded)), 'completion_identity')
    require(objects == done.snapshot, 'completion_snapshot')
    require(binding.original_ports.pair is pair and host.guard.original is None
            and binding.pair_attempted is True and binding.fresh_accepted is True
            and binding.start_attempted is True and binding.finish_attempted is True
            and type(binding.inputs) is HeldInputs and type(binding.proof) is RowProof,
            'completed_original_pair')
    return binding.inputs


def _samples(binding, host, inputs):
    require(type(host.samples) is list and len(host.samples) == 2, 'sample_count')
    require(all(type(row) is tuple and len(row) == 3 for row in host.samples), 'sample_shape')
    require(binding.before is inputs.clock_before and binding.after is inputs.clock_after,
            'clock_bookends')
    require(inputs.pinned == host.sampling.sampler.pinned
            and inputs.pre_capture == host.samples[0][1]
            and inputs.post_capture == host.samples[1][1], 'retained_capture_inputs')
    checkpoints = binding.proof.checkpoints
    require(checkpoints.pre is not None and checkpoints.pre == host.samples[0][0]
            and checkpoints.post == host.samples[1][0], 'retained_checkpoints')
    require(inputs.supervisor_pid == host.supervisor_identity['pid']
            and inputs.tracer_sha256 == binding.tracer_sha256
            and binding.capture == binding._capture(), 'retained_capture_source')


def _snapshot(host, collector, inputs):
    snapshot = host.keeper.snapshot
    require(host.final_snapshot is snapshot and snapshot.done is True
            and snapshot.wait_status == 0 and snapshot.stdout_eof is True
            and snapshot.stderr_eof is True, 'keeper_final_state')
    require(not snapshot.faults and not snapshot.pending and not snapshot.stderr,
            'keeper_clean')
    require(snapshot.close_reason == 'requested' and snapshot.close_error is None
            and snapshot.close_error_ns is None, 'keeper_requested_close')
    require(snapshot.ready_ns == inputs.ready_ns == collector.ready_ns
            and inputs.collector_start_ns == collector.start_ns, 'ready_start_agreement')
    require(inputs.guard_close_start_ns == snapshot.close_started_ns
            and inputs.close_completion_ns == snapshot.close_completed_ns, 'close_agreement')
    require(snapshot.ready_ns <= snapshot.ready_received_ns <= snapshot.close_started_ns
            <= snapshot.close_completed_ns <= snapshot.final_received_ns, 'keeper_chronology')
    require(snapshot.close_completed_ns <= snapshot.ready_ns+CLOSE_BOUND_NS, 'close_bound')
    return snapshot


def _source(binding, supervisor, outcome):
    host, collector = _actors(binding, supervisor, outcome)
    inputs = _completion(binding, host)
    _samples(binding, host, inputs)
    snapshot = _snapshot(host, collector, inputs)
    # Preserve every retained value used by this export, not only its selected row.
    state = deepcopy((binding.capture, inputs, binding.proof, host.samples,
        collector.chain, collector.binding_turns, collector.final_acceptance,
        collector.metadata_inputs, collector.candidates, collector.final_census,
        collector.ready_ns, collector.start_ns, collector.start_post_ns,
        collector.trace.loss, collector.trace.journal_failed,
        collector.meta.loss, collector.meta.journal_failed,
        collector.trace.receipts(), collector.meta.receipts(),
        collector.trace.raw, collector.meta.raw, snapshot))
    return host, collector, snapshot, state


def produce(trace_binding, supervisor, outcome, *, structural_pins, replay_pins):
    """No arbitrary proof, sample, clock, wait or settlement callback is accepted."""
    try:
        host, collector, snapshot, state = _source(trace_binding, supervisor, outcome)
        inputs = trace_binding.inputs
        witness = produce_witness(collector, structural_pins=structural_pins,
                                  replay_pins=replay_pins)
        samples = tuple(digest(sample[1], pinned=inputs.pinned) for sample in host.samples)
        raw = encode(collector_witness=witness, clock_before=trace_binding.before,
            clock_after=trace_binding.after, sample_sha256=samples,
            ready_ns=inputs.ready_ns, collector_start_ns=inputs.collector_start_ns,
            close_started_ns=snapshot.close_started_ns,
            close_completed_ns=snapshot.close_completed_ns,
            close_reason=snapshot.close_reason, close_error=snapshot.close_error,
            close_error_ns=snapshot.close_error_ns)
        h2, c2, s2, after = _source(trace_binding, supervisor, outcome)
        require(h2 is host and c2 is collector and s2 is snapshot and after == state,
                'unchanged_complete_source_snapshot')
        return raw
    except (TypeError, ValueError, KeyError, AttributeError, RecursionError) as exc:
        raise CustodyError('trace_observation:producer_shape') from exc
