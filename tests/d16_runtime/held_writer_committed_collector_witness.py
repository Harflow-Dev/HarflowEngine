"""Canonical collector custody envelope from the actual retained producer.

Decoded evidence still requires the authenticated reopened ArtifactIO handoff,
independent original pins and later cross-role gates. This codec supplies no
launch selector, proof of artifact provenance, Result or lane release authority.
"""
from dataclasses import dataclass
import hashlib
import json
import math

from .held_writer_collector import Collector, BindingTurn, FinalAcceptance, PendingWitness
from .held_writer_committed_collector_capture import produce as capture, decode_structural
from .held_writer_committed_collector_replay import replay, Witnesses
from .policy import CustodyError

CAP = 16 * 1024 * 1024
_TURN = ('attempt first_serial last_serial candidate_start candidate_end outcome pending '
         'acceptance_clock acceptance_ns deadline diagnostics')
_FINAL = ('first_serial last_serial clock deadline metadata_settled settled diagnostics trace_loss '
          'metadata_loss trace_journal_failed metadata_journal_failed clock_error metadata_valid capture_failed')


def require(value, reason):
    if not value:
        raise CustodyError('collector_witness:' + reason)


@dataclass(frozen=True)
class Decoded:
    structural: object
    witnesses: Witnesses
    custody: object
    sha256: str


def _keys(value, keys):
    require(type(value) is dict and set(value) == set(keys.split()), 'exact_keys')


def _integer(value):
    require(type(value) is int and 0 <= value <= 2**63-1, 'integer')
    return value


def _diagnostics(value, writing):
    require(type(value) is (tuple if writing else list) and len(value) <= 16
            and all(type(v) is str and len(v) <= 512 for v in value), 'diagnostics')
    return list(value) if writing else tuple(value)


def _clock(value, writing, nullable=False):
    if value is None:
        require(nullable, 'required_clock')
        return None
    if writing:
        require(type(value) in (int, float), 'clock_type')
        if type(value) is int:
            return dict(kind='int', value=_integer(value))
        require(math.isfinite(value), 'finite_clock')
        return dict(kind='float', value=repr(value))
    _keys(value, 'kind value')
    if value['kind'] == 'int':
        return _integer(value['value'])
    require(value['kind'] == 'float' and type(value['value']) is str
            and len(value['value']) <= 32, 'float_clock')
    try:
        result = float(value['value'])
    except ValueError as exc:
        raise CustodyError('collector_witness:float_clock') from exc
    require(math.isfinite(result) and repr(result) == value['value'], 'canonical_float_clock')
    return result


def _pending(value, writing):
    if value is None:
        return None
    if writing:
        require(type(value) is PendingWitness, 'exact_pending_type')
        pid, raw = value.pid, value.raw_wait
    else:
        _keys(value, 'pid raw_wait')
        pid, raw = value['pid'], value['raw_wait']
    require(type(pid) is int and 1 < pid <= 2**31-1
            and type(raw) is (tuple if writing else list) and len(raw) == 2
            and all(type(v) is int for v in raw) and tuple(raw) == (0, 0), 'pending_original')
    return dict(pid=pid, raw_wait=list(raw)) if writing else PendingWitness(pid, tuple(raw))


def _turn(value, writing):
    if writing:
        require(type(value) is BindingTurn, 'exact_turn_type')
        source = {name: getattr(value, name) for name in _TURN.split()}
    else:
        _keys(value, _TURN)
        source = value
    result = {name: _integer(source[name]) for name in
              ('attempt', 'first_serial', 'last_serial', 'candidate_start', 'candidate_end')}
    require(type(source['outcome']) is str and source['outcome'] in
            ('accepted', 'convergence', 'previous_metadata_settled', 'refused', 'unresolved'),
            'turn_outcome')
    result['outcome'] = source['outcome']
    result['pending'] = _pending(source['pending'], writing)
    result['acceptance_clock'] = _clock(source['acceptance_clock'], writing, nullable=True)
    result['acceptance_ns'] = None if source['acceptance_ns'] is None else _integer(source['acceptance_ns'])
    result['deadline'] = _clock(source['deadline'], writing)
    result['diagnostics'] = _diagnostics(source['diagnostics'], writing)
    return result if writing else BindingTurn(**result)


def _final(value, writing):
    if writing:
        require(type(value) is FinalAcceptance, 'exact_final_type')
        source = {name: getattr(value, name) for name in _FINAL.split()}
    else:
        _keys(value, _FINAL)
        source = value
    result = {name: _integer(source[name]) for name in ('first_serial', 'last_serial')}
    for name in ('clock', 'deadline'):
        result[name] = _clock(source[name], writing)
    for name in ('metadata_settled', 'settled', 'trace_journal_failed',
                 'metadata_journal_failed', 'metadata_valid', 'capture_failed'):
        require(type(source[name]) is bool, 'final_flag')
        result[name] = source[name]
    for name in ('trace_loss', 'metadata_loss', 'clock_error'):
        require(source[name] is None or (type(source[name]) is str and len(source[name]) <= 512),
                'final_text')
        result[name] = source[name]
    result['diagnostics'] = _diagnostics(source['diagnostics'], writing)
    return result if writing else FinalAcceptance(**result)


def _witnesses(value, writing):
    if writing:
        require(type(value) is Witnesses, 'exact_witnesses')
        turns, final = value.turns, value.final
    else:
        _keys(value, 'turns final')
        turns, final = value['turns'], value['final']
    require(type(turns) is (tuple if writing else list) and 1 <= len(turns) <= 3,
            'turn_count')
    turns = [_turn(turn, writing) for turn in turns]
    final = _final(final, writing)
    return dict(turns=turns, final=final) if writing else Witnesses(tuple(turns), final)


def _canonical(value):
    raw = json.dumps(value, sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True, allow_nan=False).encode('ascii')
    require(0 < len(raw) <= CAP, 'file_cap')
    return raw


def _pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, 'duplicate_key')
        result[key] = value
    return result


def produce(collector, *, structural_pins, replay_pins):
    """Capture the same original collector; no prepared witness input exists."""
    require(type(collector) is Collector and collector.original_bindings is not None,
            'exact_original_producer')
    turns, final = collector.binding_turns, collector.final_acceptance
    witnesses = Witnesses(turns, final)
    mapped = _witnesses(witnesses, True)
    structural = capture(collector, pins=structural_pins)
    require(collector.binding_turns is turns and collector.final_acceptance is final,
            'unchanged_original_witnesses')
    document = dict(schema='d16-held-collector-evidence-v1', variant='captured-custody',
                    structural=json.loads(structural.decode('ascii')), witnesses=mapped)
    raw = _canonical(document)
    decode(raw, structural_pins=structural_pins, replay_pins=replay_pins)
    return raw


def decode(raw, *, structural_pins, replay_pins):
    """Restore exact witness types and execute the shared retained-byte replay."""
    require(type(raw) is bytes and 0 < len(raw) <= CAP, 'file_cap')
    try:
        document = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
            parse_constant=lambda x: (_ for _ in ()).throw(CustodyError('collector_witness:constant')))
    except (ValueError, TypeError, UnicodeError, RecursionError) as exc:
        raise CustodyError('collector_witness:encoding') from exc
    _keys(document, 'schema variant structural witnesses')
    require(document['schema'] == 'd16-held-collector-evidence-v1'
            and document['variant'] == 'captured-custody' and _canonical(document) == raw,
            'canonical_schema')
    structural = decode_structural(_canonical(document['structural']), pins=structural_pins)
    witnesses = _witnesses(document['witnesses'], False)
    require(_witnesses(witnesses, True) == document['witnesses'], 'witness_roundtrip')
    custody = replay(structural, structural_pins=structural_pins,
                     pins=replay_pins, witnesses=witnesses)
    return Decoded(structural, witnesses, custody, hashlib.sha256(raw).hexdigest())
