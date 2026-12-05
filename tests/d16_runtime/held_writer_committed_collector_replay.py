"""Pure custody replay over retained collector bytes and trusted local witnesses.

Witnesses are not yet part of the reopened canonical artifact. This reducer is
therefore not a selectable wrapper authority and yields neither Result nor lane
proof. Exact producer types only classify the in-process staging interface.
`previous_metadata_settled` remains a representable diagnostic status, but a
retry-only zero-command witness is preserved/refused rather than qualified.
The selected HostConnect finish path consumes one gate and does not produce
that retry state; this codec does not add retry acceptance.
"""
from dataclasses import dataclass, field
import json
import math

from .held_writer_collector import BindingTurn, FinalAcceptance, PendingWitness
from .held_writer_committed_collector_capture import (
    Pins, Transcript, decode_structural,
)
from . import held_writer_collector_turn as turn
from .pid_trace_kernel import decode as decode_kernel
from .pid_trace_observer import Observer, PS
from .pid_trace_host import Refusal
from .policy import CustodyError, Identity

NS = 1_000_000_000


def require(value, reason):
    if not value:
        raise CustodyError('collector_replay:' + reason)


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


@dataclass(frozen=True)
class CustodyReplay:
    original_pid: int
    raw_status: int
    chain: tuple
    candidates: tuple
    consumed: int
    convergence: tuple
    diagnostics: tuple


@dataclass
class _State:
    candidates: list = field(default_factory=list)
    convergence: list = field(default_factory=list)
    turn_growing: bool = False


def _integer(value, low=0, high=2**63-1):
    require(type(value) is int and low <= value <= high, 'integer')
    return value


def _number(value):
    require(type(value) in (int, float), 'clock_type')
    if type(value) is int:
        return _integer(value)
    require(math.isfinite(value), 'finite_clock')
    return value


def _diagnostics(value):
    require(type(value) is tuple and len(value) <= 16
            and all(type(v) is str and len(v) <= 512 for v in value), 'diagnostics')


def _supervisor(pins, structural):
    require(type(pins) is ReplayPins and type(pins.supervisor) is SupervisorIdentity,
            'independent_replay_pins')
    s = pins.supervisor
    require(type(s.identity) is Identity and s.identity.pid == structural.supervisor_pid
            and s.identity.boot_uuid == structural.binding.boot, 'original_supervisor')
    _integer(s.parent_pid, 1, 2**31-1)
    require(type(s.executable) is str and s.executable.startswith('/')
            and all(p not in ('', '.', '..') for p in s.executable[1:].split('/'))
            and '\x00' not in s.executable, 'original_supervisor_executable')
    _integer(pins.ready_ns, 1)
    _integer(pins.guardian_spawn_after_ns, 1, 2**63-1-305*NS)
    require(structural.settlement_deadline_ns == pins.guardian_spawn_after_ns+305*NS,
            'guardian_derived_custody_deadline')
    return dict(pid=s.identity.pid, ppid=s.parent_pid, uid=503,
        birth=[s.identity.start_seconds, s.identity.start_microseconds],
        boot=s.identity.boot_uuid, path=s.executable, alive=True)


class _Cursor:
    def __init__(self, transcript):
        self.rows, self.position = transcript.metadata, 0

    def _next(self):
        require(self.position < len(self.rows), 'missing_command')
        row = self.rows[self.position]
        self.position += 1
        require(row.serial == self.position, 'serial_cursor')
        return row

    def kernel(self, pid):
        row = self._next()
        require(row.request == (str(pid)+'\n').encode('ascii'), 'kernel_request_order')
        return decode_kernel(row.stdout, pid)

    def metadata(self, argv, deadline):
        require(tuple(argv) == PS, 'census_command')
        row = self._next()
        require(row.request is None, 'census_request_order')
        return row.stdout


def _pending(witness, pid):
    require(type(witness) is PendingWitness and type(witness.pid) is int
            and witness.pid == pid and type(witness.raw_wait) is tuple
            and len(witness.raw_wait) == 2
            and all(type(v) is int for v in witness.raw_wait)
            and witness.raw_wait == (0, 0), 'original_pending_witness')


def _turn(witness, ordinal, cursor, state, observer, supervisor, original_pid, deadline):
    require(type(witness) is BindingTurn, 'exact_binding_turn')
    require(type(witness.attempt) is int and witness.attempt == ordinal
            and type(witness.first_serial) is int and witness.first_serial == cursor.position+1
            and type(witness.candidate_start) is int
            and witness.candidate_start == len(state.candidates), 'turn_start_scope')
    state.turn_growing = False
    evaluated = turn.evaluate(state, original_pid=original_pid,
        supervisor_pid=supervisor['pid'], census=lambda limit: observer._census(cursor, limit),
        root=lambda rows, limit: turn.root(rows, limit, pin=supervisor,
            identity=lambda row, end: observer._identity(cursor, row, end)),
        member=lambda row, rows, limit, allow_growth: turn.chain_identity(state,
            row, rows, limit, allow_growth=allow_growth,
            record=lambda value, end: observer._record(cursor, value, end),
            ps=lambda end: _ps(cursor, end)), deadline=deadline)
    require(type(witness.last_serial) is int and witness.last_serial == cursor.position
            and cursor.position <= 112 and type(witness.candidate_end) is int
            and witness.candidate_end == len(state.candidates), 'turn_end_scope')
    _pending(witness.pending, original_pid)
    _diagnostics(witness.diagnostics)
    require(_number(witness.deadline) == deadline, 'turn_deadline')
    growing = evaluated.growing or state.turn_growing or evaluated.found[-1]['path'] != '/usr/bin/fs_usage'
    if growing:
        require(witness.outcome == 'convergence' and witness.acceptance_clock is None
                and witness.acceptance_ns is None, 'convergence_witness')
        state.convergence.append('collector_binding_convergence_turn')
        return None
    require(2 <= len(evaluated.found) <= 4 and witness.outcome == 'accepted', 'accepted_turn')
    require(_number(witness.acceptance_clock) < deadline, 'binding_clock_deadline')
    return evaluated.found


def _ps(cursor, deadline):
    from .pid_trace_observations import parse_census
    return parse_census(cursor.metadata(PS, deadline))


def _freeze(rows):
    return tuple(tuple((k, tuple(v) if type(v) is list else v)
                       for k, v in sorted(row.items())) for row in rows)


def replay(transcript, *, structural_pins, pins, witnesses):
    """Replay existing grammar; caller-created derived fields confer no authority."""
    require(type(transcript) is Transcript and type(structural_pins) is Pins,
            'exact_structural_input')
    checked = decode_structural(transcript.raw, pins=structural_pins)
    supervisor = _supervisor(pins, structural_pins)
    require(type(witnesses) is Witnesses and type(witnesses.turns) is tuple
            and 1 <= len(witnesses.turns) <= 3
            and type(witnesses.final) is FinalAcceptance, 'exact_producer_witnesses')
    document = json.loads(checked.raw.decode('ascii'))
    require(document['ready_ns'] == pins.ready_ns, 'independent_guardian_ready')
    cursor, state = _Cursor(checked), _State()
    observer = Observer({'target': '/inert/collector'},
                        exactrecord_reader=lambda io, pid, limit: io.kernel(pid))
    observer.boot = structural_pins.binding.boot
    custody_end = structural_pins.settlement_deadline_ns
    deadline = min(min(custody_end, pins.ready_ns+60*NS)/NS,
                   document['start_ns']/1e9+2.5)
    try:
        return _replay(checked, document, cursor, state, observer, supervisor,
                       deadline, custody_end, witnesses)
    except Refusal as exc:
        raise CustodyError('collector_replay:predicate_refusal') from exc


def _replay(checked, document, cursor, state, observer, supervisor, deadline, custody_end, witnesses):
    accepted = None
    diagnostics = ()
    for ordinal, witness in enumerate(witnesses.turns, 1):
        require(accepted is None, 'turn_after_acceptance')
        accepted = _turn(witness, ordinal, cursor, state, observer, supervisor,
                         checked.original_pid, deadline)
        require(witness.diagnostics[:len(diagnostics)] == diagnostics,
                'cumulative_turn_diagnostics')
        diagnostics = witness.diagnostics
    require(accepted is not None and accepted == document['chain']
            and state.candidates == document['candidates'], 'reconstructed_chain_candidates')
    last = witnesses.turns[-1]
    stamp = _integer(last.acceptance_ns, 1)
    require(document['start_ns']/NS <= last.acceptance_clock <= stamp/NS,
            'acceptance_clock_order')
    require(document['start_ns'] <= stamp < document['start_ns']+2_500_000_000,
            'binding_ns_deadline')
    binding_rows = document['metadata'][:cursor.position]
    require(all(max(row['registry']['wait_ns'], *row['registry']['eof_ns'].values()) <= stamp
                for row in binding_rows), 'binding_metadata_before_acceptance')
    require(stamp <= document['root']['original']['wait_ns'], 'pending_before_original_terminal')
    final = witnesses.final
    _diagnostics(final.diagnostics)
    require(final.diagnostics[:len(diagnostics)] == diagnostics, 'final_cumulative_diagnostics')
    require(type(final.first_serial) is int and final.first_serial == cursor.position+1,
            'final_start_scope')
    first_final = document['metadata'][cursor.position:cursor.position+1]
    require(first_final and all(stamp <= value for value in
            [first_final[0]['original']['wait_ns'], *first_final[0]['original']['eof_ns'].values()]),
            'final_metadata_after_acceptance')
    rows = observer._census(cursor, final.deadline)
    require(rows == document['final_census'] and cursor.position == len(cursor.rows)
            and type(final.last_serial) is int and final.last_serial == cursor.position,
            'final_exact_consumption')
    known = {row['pid'] for row in state.candidates}
    require(not any(row['pid'] in known or row['ppid'] in known for row in rows), 'known_set_absence')
    _final(final, custody_end, document)
    return CustodyReplay(checked.original_pid, checked.raw_status, _freeze(accepted),
        _freeze(state.candidates), cursor.position, tuple(state.convergence), final.diagnostics)


def _final(final, custody_end, document):
    _diagnostics(final.diagnostics)
    require(_number(final.deadline) == custody_end/NS
            and _number(final.clock) < final.deadline, 'final_acceptance_clock')
    require(final.metadata_settled is True and final.settled is True, 'final_positive_settlement')
    for name in ('trace_journal_failed', 'metadata_journal_failed', 'metadata_valid', 'capture_failed'):
        require(type(getattr(final, name)) is bool, 'final_observation_flag')
    for name in ('trace_loss', 'metadata_loss', 'clock_error'):
        value = getattr(final, name)
        require(value is None or (type(value) is str and len(value) <= 512), 'final_observation_text')
    require(final.trace_journal_failed is False and final.metadata_journal_failed is False
            and final.clock_error is None, 'final_original_custody_health')
    require(all(row['registry']['wait_ns']/NS <= final.clock
                and all(value/NS <= final.clock for value in row['registry']['eof_ns'].values())
                for row in [document['root'], *document['metadata']]), 'final_after_original_settlement')
