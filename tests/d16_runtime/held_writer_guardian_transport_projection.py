"""Original inner-owned transport projection; no callbacks, I/O or publication."""
from copy import deepcopy
from dataclasses import asdict
import hashlib
import re

from .held_guardian_keeper import Snapshot, READY, FINAL
from .held_guardian_keeper_thread import Adapter, WaitRefusal
from .held_writer_guardian_identity import GuardianIdentityProbe, GuardianObservation
from .held_writer_guardian_transport_codec import SCHEMA, encode, CodecError
from .held_writer_host_connect import HostConnect
from .held_writer_supervisor import Supervisor, Outcome, FinalReceipt
from .policy import CustodyError


def require(ok, reason):
    if not ok:
        raise CustodyError('guardian projection: ' + reason)


def digest(raw):
    return hashlib.sha256(raw).hexdigest() if type(raw) is bytes else None


def identity(row):
    return {key: getattr(row, key) for key in ('pid', 'parent', 'uid', 'boot',
        'start_seconds', 'start_microseconds', 'executable')}


class GuardianTransportProjection:
    """Freeze independent pins before the original Supervisor runs.

    A returned canonical record is transport consistency evidence only. Refused
    or incomplete source facts stay local; this object never invokes a sink.
    """
    def __init__(self, host, supervisor, *, expected, attempt):
        require(type(host) is HostConnect and type(supervisor) is Supervisor,
                'original owners')
        require(not supervisor.used and host.original is None and host.keeper is None,
                'freeze before original run')
        require(type(host.guardian_identity) is GuardianIdentityProbe,
                'configured guardian observation')
        require(type(attempt) is str and re.fullmatch(r'[0-9a-f]{32}', attempt)
                and type(expected) is dict and type(expected.get('attempt')) is str
                and expected['attempt'] == attempt,
                'independent attempt')
        self.host, self.supervisor = host, supervisor
        self.expected, self.attempt = deepcopy(expected), attempt
        self.probe, self.ports = host.guardian_identity, supervisor.p
        self.inner = deepcopy(host.supervisor_identity)
        self.used = False
        self.document = self.raw = self.error = self.observations = None
        self._ports()

    def _ports(self):
        require(self.supervisor.p is self.ports, 'original ports')
        for name in ('spawn', 'keeper_factory', 'ready', 'final_receipt',
                     'collector_finalize', 'sampler_settled'):
            callback = getattr(self.ports, name)
            require(getattr(callback, '__self__', None) is self.host
                    and getattr(callback, '__func__', None) is getattr(HostConnect, name),
                    'exact host port ' + name)

    def project(self, outcome):
        require(not self.used, 'one-shot')
        self.used = True
        try:
            self._ports()
            self._source(outcome)
            self.document = self._document()
            # Missing clocks and other adverse facts can still be represented,
            # but a positive candidate must pass every canonical timing check.
            try:
                self.raw = encode(self.document, expected=self.expected)
            except CodecError:
                self.document['eligible'] = False
                self.raw = encode(self.document, expected=self.expected)
            return self.raw
        except BaseException as exc:
            self.error = exc
            raise

    def _capture_observations(self, outcome):
        h = self.host
        self.observations = dict(snapshot=h.final_snapshot, transport=h.transport_facts,
            final_bytes=h.final_bytes, retained_bytes=h.retained_bytes,
            ready_bytes=h.ready_bytes, metadata=self.probe.observation,
            final_decoded=h.final_decoded, outcome=outcome)

    def _source(self, outcome):
        h, s = self.host, self.supervisor
        self._capture_observations(outcome)
        require(type(outcome) is Outcome and s._returned_outcome is outcome,
                'exact returned outcome')
        require(type(h.keeper) is Adapter and outcome.keeper is s.keeper is h.keeper
                and outcome.original is s.original is h.original is h.keeper.child,
                'original keeper and child')
        require(len(outcome.pipes) == 3 and all(a is b is c for a, b, c in
            zip(outcome.pipes, s.pipes, (h.keeper.stdin, h.keeper.stdout, h.keeper.stderr))),
            'original pipes')
        require(type(h.final_snapshot) is Snapshot and h.final_snapshot is h.keeper.snapshot,
                'exact final snapshot')
        require(h.guardian_identity is self.probe and self.probe.used
                and self.probe.error is None and self.probe.observation is h.guardian_observation
                and type(self.probe.observation) is GuardianObservation,
                'accepted original metadata')
        observed = self.probe.observation
        require(identity(observed.before) == identity(observed.after) and
                identity(observed.before) == self.expected['guardian'] and
                identity(observed.inner) == self.expected['inner'] and
                h.supervisor_identity == self.inner and
                self.inner['pid'] == observed.inner.pid and
                observed.before.pid == h.original.pid and
                h.boot == self.expected['boot'] and h.nonce == self.expected['case_nonce'],
                'fixed original identity')
        require(outcome.kind in ('confirmed', 'adverse_settled') and h.guard.original is None,
                'originals unresolved')
        require(h.final_reader is not None and all(
            any(row.get('name') == name and row.get('data') is raw
                and row.get('refusal') is None for row in h.final_reader.receipts)
            for name, raw in (('held-final.json', h.final_bytes),
                              ('held-retained.json', h.retained_bytes))),
                'original final reader bytes')
        receipt = h.final_decoded
        require(type(receipt) is FinalReceipt and receipt.raw is h.final_bytes
                and receipt.disposition_complete is True and receipt.guardian_return_allowed is True
                and receipt.nonce == h.nonce and receipt.boot == h.boot
                and type(h.ready_bytes) is bytes and type(h.retained_bytes) is bytes,
                'settled artifact provenance')
        require(h.raw_wait is not None and h.raw_wait[0] == h.original.pid
                and h.raw_wait[1] == (0 if receipt.qualification_candidate else 76 << 8),
                'original raw status and final result')

    def _document(self):
        h, snap = self.host, self.host.final_snapshot
        facts = self.observations['transport']
        doc = {key: deepcopy(value) for key, value in self.expected.items() if key != 'boot'}
        doc['schema'] = SCHEMA
        doc['spawn'] = dict(zip(('before_ns', 'after_ns'), h.spawn_bracket))
        doc['streams'] = {name: dict(bytes_hex=getattr(snap, name).hex(),
            sha256=digest(getattr(snap, name)), eof=getattr(snap, name + '_eof'),
            eof_ns=getattr(snap, name + '_eof_ns')) for name in ('stdout', 'stderr')}
        frames = {'ready': None, 'final': None}
        for part in snap.stdout.split(b'\n')[:-1]:
            line = part + b'\n'
            ready, final = READY.fullmatch(line), FINAL.fullmatch(line)
            if ready and ready[1].decode() == h.nonce and frames['ready'] is None and frames['final'] is None:
                frames['ready'] = line
            elif final and final[1].decode() == h.nonce and frames['final'] is None:
                frames['final'] = line
        doc['frames'] = dict(ready_ns=snap.ready_ns, ready_received_ns=snap.ready_received_ns,
            final_received_ns=snap.final_received_ns,
            ready_sha256=digest(frames['ready']), final_sha256=digest(frames['final']))
        refusal = facts['wait_refusal']
        require(refusal is None or type(refusal) is WaitRefusal, 'wait refusal type')
        doc['wait'] = dict(pid=h.raw_wait[0], raw_status=h.raw_wait[1],
            exit_code=snap.wait_status if refusal is None else None,
            before_ns=facts['wait_before_ns'], after_ns=facts['wait_after_ns'],
            refusal=None if refusal is None else asdict(refusal))
        doc['faults'] = sorted(set(snap.faults + facts['timing_faults']))
        doc['files'] = dict(ready_sha256=digest(h.ready_bytes), final_sha256=digest(h.final_bytes),
                            retained_sha256=digest(h.retained_bytes))
        doc['eligible'] = True
        return doc
