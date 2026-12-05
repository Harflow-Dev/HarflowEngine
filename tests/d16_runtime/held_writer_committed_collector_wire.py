"""Pure canonical collector witness wire and independent scope pins."""
from dataclasses import dataclass
import json
import math

from .held_writer_collector_turn import BindingTurn, FinalAcceptance, PendingWitness
from .policy import CustodyError, Identity

CAP = 16 * 1024 * 1024
NS = 1_000_000_000

@dataclass(frozen=True)
class SupervisorIdentity:
    identity: Identity
    parent_pid: int
    executable: str


@dataclass(frozen=True)
class ReplayPins:
    supervisor: SupervisorIdentity
    ready_ns: int
    guardian_spawn_after_ns: int


@dataclass(frozen=True)
class Witnesses:
    turns: tuple
    final: FinalAcceptance


_TURN = ('attempt first_serial last_serial candidate_start candidate_end outcome pending '
         'acceptance_clock acceptance_ns deadline diagnostics')
_FINAL = ('first_serial last_serial clock deadline metadata_settled settled diagnostics trace_loss '
          'metadata_loss trace_journal_failed metadata_journal_failed clock_error metadata_valid capture_failed')


def require(value, reason):
    if not value:
        raise CustodyError('collector_witness:' + reason)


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



def _scope_require(value, reason):
    if not value:
        raise CustodyError('collector_replay:' + reason)


def _scope_integer(value, low=0, high=2**63-1):
    _scope_require(type(value) is int and low <= value <= high, 'integer')
    return value


def _supervisor(pins, structural):
    _scope_require(type(pins) is ReplayPins and type(pins.supervisor) is SupervisorIdentity,
            'independent_replay_pins')
    s = pins.supervisor
    _scope_require(type(s.identity) is Identity and s.identity.pid == structural.supervisor_pid
            and s.identity.boot_uuid == structural.binding.boot, 'original_supervisor')
    _scope_integer(s.parent_pid, 1, 2**31-1)
    _scope_require(type(s.executable) is str and s.executable.startswith('/')
            and all(p not in ('', '.', '..') for p in s.executable[1:].split('/'))
            and '\x00' not in s.executable, 'original_supervisor_executable')
    _scope_integer(pins.ready_ns, 1)
    _scope_integer(pins.guardian_spawn_after_ns, 1, 2**63-1-305*NS)
    _scope_require(structural.settlement_deadline_ns == pins.guardian_spawn_after_ns+305*NS,
            'guardian_derived_custody_deadline')
    return dict(pid=s.identity.pid, ppid=s.parent_pid, uid=503,
        birth=[s.identity.start_seconds, s.identity.start_microseconds],
        boot=s.identity.boot_uuid, path=s.executable, alive=True)
