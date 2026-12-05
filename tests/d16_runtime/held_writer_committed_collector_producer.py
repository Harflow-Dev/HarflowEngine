"""Acquire collector artifacts only from retained authentic originals."""
from copy import deepcopy
import json

from .held_writer_collector import Collector
from .held_writer_native_wait import NativeWait
from .held_writer_collector_original_receipts import OriginalReceiptTransport
from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
from .held_writer_collector_no_creation import NoCreation
from .held_writer_held_trace_binding import HeldTraceBinding
from .held_writer_committed_collector import (
    _binding, _receipt, _encode as _absence_encode, _SCHEMA,
    require as _absence_require,
)
from .held_writer_committed_collector_capture import (
    _pins, _encode, decode_structural, require,
)
from .held_writer_committed_collector_wire import (
    Witnesses, _witnesses, _canonical, _supervisor, _scope_require,
    require as _witness_require,
)
from .pid_trace_kernel import argv as kernel_argv


def produce_absent(no_creation, outcome, binding):
    """Consume the selected original verifier, never caller-made receipt data."""
    envelope = _binding(binding)
    _absence_require(type(no_creation) is NoCreation
            and type(no_creation.trace_binding) is HeldTraceBinding,
            'selected_original_noncreation')
    receipt = no_creation.produce(outcome)
    record = _receipt(receipt, binding)
    return _absence_encode(dict(schema=_SCHEMA, variant='absent', disposition=81,
                        binding=envelope, receipt=record))


def _registry(record):
    return {k: deepcopy(record[k]) for k in ('pid', 'argv', 'wait', 'wait_ns', 'eof', 'eof_ns')}


def _original(transport, role):
    row = transport._receipts[role]
    return {k: deepcopy(row[k]) for k in
            ('pid', 'argv', 'raw_wait', 'returncode', 'wait_ns', 'eof', 'eof_ns', 'uncertainty')}


def _stream(transport, role):
    return dict(stdout=bytes(transport.raw[role+'_stdout']).hex(),
                stderr=bytes(transport.raw[role+'_stderr']).hex())


def _source(transport, roles):
    require(not transport.acquisition_unknown and not transport.wait_uncertain
            and not transport.loss and not transport.journal_failed
            and not transport._wait_unknown and transport._read_context is None
            and set(transport.registry) == set(roles)
            and set(transport._receipts) == set(roles)
            and set(transport.retained_originals) == set(roles)
            and set(transport.retained_waiters) == set(roles), 'source_original_roster')
    require(set(transport.raw) == {r+'_'+s for r in roles for s in ('stdout', 'stderr')},
            'source_stream_roster')
    for role in roles:
        record, child = transport.registry[role], transport.retained_originals[role]
        waiter = transport.retained_waiters[role]
        require(type(waiter) is NativeWait, 'source_exact_waiter')
        binding = transport._bindings[role]
        pipes = binding[2]
        require(type(pipes) is tuple and len(pipes) == 3
                and all(actual is saved for actual, saved in zip(
                    (child.stdin, child.stdout, child.stderr), pipes))
                and all(actual is saved for actual, saved in zip(
                    (waiter.stdin, waiter.stdout, waiter.stderr), pipes)),
                'source_original_stream_binding')
        require(type(waiter) is NativeWait and waiter._refusal is None
                and record['process'] is child and waiter.original is child
                and transport._bindings[role][0] is record
                and transport._bindings[role][1] is child
                and transport._waiter_bindings[role] is waiter
                and record['pid'] == child.pid == waiter.pid
                and waiter.raw_result == tuple(transport._receipts[role]['raw_wait'])
                and waiter.returncode == record['wait'], 'source_original_binding')


def produce(collector, *, pins):
    """Capture authentic retained originals; no Result or callback is accepted."""
    binding = _pins(pins)
    require(type(collector) is Collector and collector.original_bindings is not None
            and type(collector.trace) is OriginalReceiptTransport
            and type(collector.meta) is OwnedMetadataIdentityTransport
            and collector.bound is True and collector.settled is True
            and collector.input_uncertain is False, 'source_bound_collector')
    c, trace, meta = collector, collector.trace, collector.meta
    Collector.validate_original_bindings(trace, meta, c.original_bindings, trace.now_ns)
    require(trace.now_ns is meta.now_ns and meta.metadata_role is None
            and meta._identity_interruption is None and not meta._identity_query_active,
            'source_metadata_settled')
    roles = ['metadata_'+str(n) for n in range(1, meta.metadata_serial+1)]
    require(0 < len(roles) <= 256, 'metadata_count')
    _source(trace, ['trace'])
    _source(meta, roles)
    require(set(meta._identity_rows) == set(roles), 'source_identity_roster')
    inputs = set()
    rows = []
    for serial, role in enumerate(roles, 1):
        argv = tuple(meta.registry[role]['argv'])
        request = None
        if argv == tuple(kernel_argv(pins.kernel_reader)):
            inputs.add(serial)
            require(serial in c.metadata_inputs, 'source_missing_input')
            request = c.metadata_inputs[serial].hex()
        rows.append(dict(serial=serial, registry=_registry(meta.registry[role]),
            original=_original(meta, role), streams=_stream(meta, role), request=request,
            identity=deepcopy(meta._identity_rows[role])))
    require(set(c.metadata_inputs) == inputs, 'source_input_roster')
    document = dict(schema='d16-held-collector-evidence-v1', variant='captured',
        binding=binding, ready_ns=c.ready_ns, start_ns=c.start_ns,
        start_post_ns=c.start_post_ns, root=dict(registry=_registry(trace.registry['trace']),
        original=_original(trace, 'trace'), streams=_stream(trace, 'trace')),
        metadata=rows, chain=deepcopy(c.chain), candidates=deepcopy(c.candidates),
        final_census=deepcopy(c.final_census))
    raw = _encode(document)
    decode_structural(raw, pins=pins)
    return raw


def produce_witness(collector, *, structural_pins, replay_pins):
    """Capture the same original collector; no prepared witness input exists."""
    _witness_require(type(collector) is Collector and collector.original_bindings is not None,
            'exact_original_producer')
    turns, final = collector.binding_turns, collector.final_acceptance
    witnesses = Witnesses(turns, final)
    mapped = _witnesses(witnesses, True)
    structural = produce(collector, pins=structural_pins)
    _witness_require(collector.binding_turns is turns and collector.final_acceptance is final,
            'unchanged_original_witnesses')
    retained = json.loads(structural.decode('ascii'))
    _witness_require(_witnesses(mapped, False) == witnesses, 'witness_roundtrip')
    document = dict(schema='d16-held-collector-evidence-v1', variant='captured-custody',
                    structural=retained, witnesses=mapped)
    raw = _canonical(document)
    _supervisor(replay_pins, structural_pins)
    _scope_require(retained['ready_ns'] == replay_pins.ready_ns,
                     'independent_guardian_ready')
    return raw
