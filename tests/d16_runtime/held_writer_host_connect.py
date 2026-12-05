"""Closed injected healthy-writer host composition; no ambient effect defaults."""
from copy import deepcopy
from dataclasses import dataclass
import os
import signal

from .held_writer_interruption import Interruption
from .held_guardian_keeper_thread import Adapter
from .held_writer_wait_timing import WaitTiming
from .held_writer_guardian_identity import GuardianIdentityProbe
from .held_writer_case_reader import CaseReader
from .held_writer_final_reader import FinalReader
from .held_writer_final_evidence import decode_final_evidence
from .held_writer_sampler import Sampler
from .held_writer_collector import Collector
from .held_writer_checkpoint import Projection, pair
from .held_writer_supervisor import (Ports, SpawnResult, Ready, Sample,
                                    CollectorEvidence)
from .held_writer_ready_metadata import ReadyMetadata, ReadyMetadataPorts
from .policy import CustodyError

NS = 1_000_000_000


def require(condition, reason):
    if not condition:
        raise CustodyError(reason)


@dataclass(frozen=True)
class Sampling:
    sampler: Sampler
    registry: object


@dataclass(frozen=True)
class Admission:
    """A separately scoped metadata original registry and its closed probe."""
    registry: object
    probe: object  # (pinned, expected_supervisor, deadline_ns) -> canonical rows


class _Guarded:
    def __init__(self, original, guard):
        self.original, self.guard = original, guard

    def __getattr__(self, name):
        self.guard.check()
        value = getattr(self.original, name)
        return self.guard.wrap(value) if callable(value) else value


class HostConnect:
    """Adapt verified descriptors and explicit factories to Supervisor.Ports.

    Factories receive the one interruption guard and identical guarded clock.
    They must guard acquisition before wrappers and retain uncertain originals.
    No callback here grants ambient command, filesystem or process authority.
    """
    _ready_metadata_ports = None
    _ready_metadata = None

    def __init__(self, *, base, nonce, boot, observer_sha256, supervisor_identity,
                 spawn_factory, keeper_options, ready_directory_fd,
                 recorder_directory_fd, ready_directory, recorder_directory,
                 filesystem, sampler_factory, admission, collector_factory,
                 now_ns, park, recorder, guardian_identity=None,
                 require_raw_guardian_roster=False, require_raw_fresh_admission=False,
                 ready_metadata_ports=None):
        require(type(require_raw_guardian_roster) is bool, 'raw guardian roster mode')
        self.require_raw_guardian_roster = require_raw_guardian_roster
        self._raw_guardian_roster_mode = require_raw_guardian_roster
        require(ready_directory_fd != recorder_directory_fd
                and (ready_directory.get('device'), ready_directory.get('inode'))
                != (recorder_directory.get('device'), recorder_directory.get('inode')), 'distinct recorder directory')
        selected = ready_metadata_ports is not None
        require((type(ready_metadata_ports) is ReadyMetadataPorts
                 and require_raw_fresh_admission is True
                 and sampler_factory is None and admission is None) if selected
                else type(admission) is Admission, 'independent admission binding')
        self.base, self.nonce, self.boot = base, nonce, boot
        self.observer_sha256 = observer_sha256
        self.supervisor_identity = deepcopy(supervisor_identity)
        self.guard = Interruption()
        self.keeper_now_ns = now_ns
        self.now_ns = self.guard.wrap(now_ns)
        self.park, self.recorder = self.guard.wrap(park), self.guard.wrap(recorder)
        self.spawn_factory, self.keeper_options = spawn_factory, dict(keeper_options)
        self.ready_fd, self.final_fd = ready_directory_fd, recorder_directory_fd
        self.ready_directory, self.final_directory = ready_directory, recorder_directory
        self.fs, self.sampler_factory = _Guarded(filesystem, self.guard), sampler_factory
        require(guardian_identity is None or type(guardian_identity) is GuardianIdentityProbe,
                'guardian identity binding')
        self.guardian_identity, self.guardian_observation = guardian_identity, None
        require(type(require_raw_fresh_admission) is bool, 'raw fresh admission mode')
        self.require_raw_fresh_admission = require_raw_fresh_admission
        self._raw_fresh_admission_mode = require_raw_fresh_admission
        self.admission = admission
        self._fresh_provider = admission.registry if require_raw_fresh_admission and not selected else None
        if require_raw_fresh_admission and not selected:
            from .held_writer_fresh_admission import FreshAdmission
            require(type(admission.registry) is FreshAdmission
                    and getattr(admission.probe, '__self__', None) is admission.registry
                    and getattr(admission.probe, '__func__', None) is FreshAdmission.probe,
                    'exact fresh admission provider')
            admission.registry.bind_host(self.guard, self.keeper_now_ns,
                self.supervisor_identity['pid'], self.boot)
        self.collector_factory = collector_factory
        self.original = self.keeper = self.sampling = self.collector = None
        self.ready_bytes = self.ready_reader = self.token = self.admitted = None
        self.first = None
        self.samples = []
        self.spawn_used = self.selector_used = self.bound = False
        self.sampling_attempted = self.ready_attempted = self.fresh_attempted = False
        self.spawn_bracket = None
        self.final_reader = self.final_snapshot = self.final_decoded = None
        self.final_bytes = self.retained_bytes = None
        self.raw_wait = None
        self._wait_timing = WaitTiming(self.keeper_now_ns, self.guard)
        self.retained = []
        self.retained_scopes = {name: [] for name in ('spawn', 'sampler', 'collector')}
        self.factory_returns = {}
        self._ready_metadata_ports = ready_metadata_ports
        self._ready_metadata = ReadyMetadata(self, ready_metadata_ports) if selected else None
        if selected:
            self.retained_scopes['fresh'] = []

    def retain(self, original):
        # Factories call this immediately after acquisition, before inspecting it.
        self.retained.append(original)

    def _factory(self, scope, function, *args):
        def retain(original):
            self.retained_scopes[scope].append(original)
            self.retain(original)
        def invoke():
            result = function(*args, retain)
            # Retain even if an inner callback swallowed the latched interrupt.
            self.factory_returns[scope] = result
            if scope == 'spawn' and type(result) is SpawnResult:
                self.original = result.original
            elif scope == 'sampler':
                self.sampling = result
            elif scope == 'collector':
                self.collector = result
            return result
        return self.guard.call(invoke)

    def ports(self):
        return Ports(self.now_ns, self.spawn, self.keeper_factory, self.ready,
            self.sample, self.fresh_gate, self.collector_start, self.collector_finish,
            self.collector_finalize, self.sampler_settled, self.final_receipt,
            self.observe_keeper, pair, lambda event, deadline: self.recorder('host', event))

    def spawn(self, binding):
        require(not self.spawn_used, 'host spawn one-shot')
        self.spawn_used = True
        result = self._factory('spawn', self.spawn_factory, binding)
        self.original = getattr(result, 'original', None)
        require(type(result) is SpawnResult, 'host spawn origin')
        require(self.original is None or any(item is self.original for item in self.retained_scopes['spawn']),
                'original not retained at acquisition')
        require(all(item is self.original for item in self.retained_scopes['spawn'])
                and (result.kind != 'pre_call_refused' or not self.retained_scopes['spawn']),
                'unregistered spawn acquisition')
        return result

    def _waitpid(self, pid, flags):
        # Keeper is the sole writer. Publishing an immutable primitive tuple is
        # atomic; no fallible lock/recorder work occurs after the actual reap.
        if self.raw_wait is not None:
            require(self.raw_wait[0] == pid, 'guardian cached wait pid')
            return self.raw_wait
        before = self._wait_timing.sample('before')
        try:
            reply = self.keeper_options['waitpid'](pid, flags)
        except BaseException as exc:
            if not isinstance(exc, Exception) and self.guard.original is None:
                self.guard.original = exc
            self._wait_timing.finish(before)
            raise
        if (type(reply) is tuple and len(reply) == 2
                and all(type(v) is int for v in reply) and reply[0] == pid):
            self.raw_wait = reply
        self._wait_timing.finish(before, pending=(type(reply) is tuple
            and len(reply) == 2 and all(type(v) is int for v in reply)
            and reply == (0, 0)))
        return reply

    @property
    def transport_facts(self):
        return dict(self._wait_timing.facts(), raw_wait=self.raw_wait,
                    wait_refusal=None if self.keeper is None else self.keeper.wait_refusal)

    def owned_wait_receipt(self):
        return self.raw_wait

    def keeper_factory(self, original, start, complete):
        require(original is self.original and self.keeper is None, 'sole guardian keeper')
        options = dict(self.keeper_options)
        options['waitpid'] = self._waitpid
        self.spawn_bracket = (start, complete)
        self.keeper = Adapter(original, nonce=self.nonce, spawn_start_ns=start,
            spawn_complete_ns=complete, now_ns=self.keeper_now_ns, **options)
        return self.keeper

    def observe_keeper(self, predicate, deadline):
        require(self.keeper is not None, 'keeper absent')
        while not predicate(self.keeper.snapshot):
            now = self.now_ns()
            require(type(now) is int and 0 < now < deadline <= 2**63-1,
                    'keeper observation deadline')
            self.park(min(.01, (deadline-now)/NS))

    def _selected_metadata(self):
        selected = self._ready_metadata_ports is not None
        require((type(self._ready_metadata) is ReadyMetadata
                 and self._ready_metadata.ports is self._ready_metadata_ports
                 and self._ready_metadata.host is self) if selected
                else self._ready_metadata is None, 'ready metadata selection changed')
        return self._ready_metadata

    def ready(self, snapshot, deadline):
        require(not self.ready_attempted, 'host ready one-shot')
        self.ready_attempted = True
        selected = self._selected_metadata()
        if selected is not None:
            require(type(snapshot.ready_ns) is int and 0 < snapshot.ready_ns <= 2**63-1,
                    'ready metadata timestamp')
            deadline = min(deadline, snapshot.ready_ns + 30 * NS)
            require(self.now_ns() < deadline, 'ready metadata deadline')
        current = self.keeper.snapshot
        require(self.sampling is None and self._open(current)
                and current.ready_frame == snapshot.ready_frame
                and current.ready_ns == snapshot.ready_ns, 'host ready one-shot snapshot')
        self.ready_reader = CaseReader(self.ready_fd,
            expected_directory=self.ready_directory, deadline_ns=deadline,
            filesystem=self.fs, now_ns=self.now_ns, recorder=self.recorder)
        captured = {}
        def read(name, cap):
            result = self.guard.call(self.ready_reader, name, cap)
            captured[name] = result['data']
            return result
        snapshot_port = lambda: self.keeper.snapshot
        if selected is not None:
            sampling = selected.bind(read, snapshot_port, deadline)
        else:
            self.sampling_attempted = True
            sampling = self._factory('sampler', self.sampler_factory, read,
                snapshot_port, self.guard, self.now_ns, deadline)
            self.sampling = sampling
            require(type(sampling) is Sampling and type(sampling.sampler) is Sampler
                    and sampling.sampler.now_ns is self.now_ns
                    and sampling.sampler.read_named is read
                    and sampling.sampler.keeper_snapshot is snapshot_port
                    and sampling.sampler.recorder is self.recorder,
                    'exact sampler binding')
            require(sampling.registry is not self.admission.registry,
                    'separate sampler admission registries')
            self.guard.call(sampling.sampler.admit)
        require(sampling.sampler.ready_ns == snapshot.ready_ns
                and sampling.sampler.ready_frame == snapshot.ready_frame,
                'ready original frame')
        if self.guardian_identity is not None:
            self.guardian_observation = self.guard.call(self.guardian_identity.observe, child=self.original, keeper=self.keeper,
                snapshot=snapshot, inner=self.supervisor_identity, boot=self.boot,
                deadline=deadline, now_ns=self.now_ns, guard=self.guard, is_open=self._open)
        if selected is not None:
            require(self._open(self.keeper.snapshot)
                    and self.keeper.snapshot.ready_frame == snapshot.ready_frame
                    and self.keeper.snapshot.ready_ns == snapshot.ready_ns
                    and self.now_ns() < deadline, 'ready closing bookend')
            selected.check()
        self.ready_bytes = captured['held-ready.json']
        self.token = object()
        return Ready(snapshot.ready_ns, self.token)

    def sample(self, ready, deadline):
        selected = self._selected_metadata()
        require(ready.admission is self.token
                and (selected is None or self.token is not None), 'sample token')
        if selected is not None:
            selected.check()
        result = self.guard.call(self.sampling.sampler.sample, deadline)
        self.samples.append(result)
        require(type(result) is tuple and len(result) == 3, 'sample receipt shape')
        evidence, capture, receipt = result
        require(type(evidence) is Projection and type(capture) is dict
                and type(receipt) is dict, 'sampler projection')
        if self.first is None:
            self.first = evidence
        return Sample(evidence.start_ns, evidence.end_ns, evidence, True)

    @staticmethod
    def _open(snapshot):
        return (snapshot.clean_ready is True and not snapshot.done
            and snapshot.close_started_ns is None and snapshot.close_reason is None
            and snapshot.wait_status is None and not snapshot.stdout_eof
            and not snapshot.stderr_eof and not snapshot.faults
            and snapshot.final_frame is None)

    @staticmethod
    def _row(role):
        return dict(pid=role['pid'], ppid=role['ppid'], uid=role['uid'],
            birth=[role['start_seconds'], role['start_microseconds']],
            boot=role['boot'], path=role['executable'], alive=True)

    def fresh_gate(self, snapshot, ready, deadline):
        require(not self.fresh_attempted, 'fresh gate one-shot')
        self.fresh_attempted = True
        selected = self._selected_metadata()
        if selected is not None:
            require(self.token is not None, 'fresh ready token absent')
            selected.check()
        require(ready.admission is self.token and self.admitted is None
                and self.first is not None and self._open(snapshot), 'fresh gate state')
        pinned = self.sampling.sampler.pinned
        require(self.supervisor_identity['pid'] not in
            {r['pid'] for r in pinned['roles'].values()}, 'admission supervisor scope')
        require(self.require_raw_fresh_admission is self._raw_fresh_admission_mode,
                'fresh admission mode changed')
        if self._raw_fresh_admission_mode:
            from .held_writer_fresh_admission import FreshAdmission
            provider = self.admission.registry
            require(provider is self._fresh_provider and type(provider) is FreshAdmission
                    and getattr(self.admission.probe, '__self__', None) is provider
                    and getattr(self.admission.probe, '__func__', None) is FreshAdmission.probe,
                    'fresh admission provider changed')
            provider.binding_check(self.guard, self.keeper_now_ns,
                self.supervisor_identity['pid'], self.boot)
            require(provider.registry is not self.sampling.registry
                    and provider.registry is not getattr(self.sampling.registry, '_io', None),
                    'separate fresh admission originals')
        rows = self.guard.call(self.admission.probe, deepcopy(pinned),
                               deepcopy(self.supervisor_identity), deadline)
        require(type(rows) is dict and set(rows) == {'writer', 'supervisor'}
            and rows['writer'] == self._row(pinned['roles']['writer'])
            and rows['supervisor'] == self._row(self.supervisor_identity),
            'fresh admission identities')
        require(self._open(self.keeper.snapshot) and self.now_ns() < deadline,
                'keeper changed during admission')
        self.admitted = dict(rows, case=self.base, boot=self.boot,
            ready_ns=ready.ready_ns, checkpoint_ok=True, keeper_open=True,
            permission=dict(case=self.base, boot=self.boot, writer_pid=rows['writer']['pid']))
        return True

    def collector_start(self, token, deadline):
        selected = self._selected_metadata()
        if selected is not None:
            require(self.token is not None, 'collector ready token absent')
            selected.check()
        require(not self.selector_used and token is self.token
                and self.admitted is not None and self.now_ns() < deadline,
                'collector one-use admission')
        self.selector_used = True
        self.collector = self._factory('collector', self.collector_factory, self.guard, self.now_ns)
        require(type(self.collector) is Collector, 'exact collector')
        require(self.collector.trace.now_ns is self.now_ns
                and self.collector.meta.now_ns is self.now_ns
                and not self.collector.trace.registry and not self.collector.meta.registry,
                'collector shared clock and empty registries')
        bindings = getattr(self.collector, 'original_bindings', None)
        from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
        require(not isinstance(self.collector.meta, OwnedMetadataIdentityTransport) or bindings is not None,
                'collector original binding required')
        if bindings is not None:
            from .held_writer_collector_original_receipts import OriginalReceiptTransport
            from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
            require(type(self.collector.trace) is OriginalReceiptTransport
                    and type(self.collector.meta) is OwnedMetadataIdentityTransport,
                    'collector exact original transports')
            sampler_io = getattr(self.sampling.registry, '_io', None)
            admission_io = (self._fresh_provider.registry if self._raw_fresh_admission_mode
                            else self.admission.registry)
            require(self.collector.trace is not sampler_io and self.collector.meta is not sampler_io
                    and self.collector.trace is not admission_io
                    and self.collector.meta is not admission_io,
                    'collector independent original registries')
            require(type(bindings) is dict and set(bindings) == {'guard', 'now_ns', 'trace', 'meta'}
                    and bindings['guard'] is self.guard and bindings['now_ns'] is self.now_ns,
                    'collector original guard binding')
            for name, transport in (('trace', self.collector.trace), ('meta', self.collector.meta)):
                captured = bindings[name]
                names = ('_wait_factory', '_native_reader') + (() if name == 'trace' else
                    ('_metadata_query', '_census_query'))
                require(type(captured) is dict and set(captured) == set(names)
                        and all(callable(captured[key]) and getattr(transport, key) is captured[key]
                                for key in names), 'collector captured original callbacks')
                require(not transport.retained_originals and not transport.retained_waiters
                        and not transport.acquisition_unknown
                        and not transport._waiter_bindings and not transport._wait_unknown
                        and not transport._receipts and not transport._bindings
                        and transport._read_context is None
                        and not transport.wait_uncertain and transport.loss is None
                        and transport.journal_failed is False
                        and not transport.events and not transport.records and not transport.raw
                        and not transport.control_sent and transport.metadata_role is None
                        and transport.metadata_serial == 0 and transport.record_overflow == 0
                        and transport.sink_records == 0 and transport.sink_bytes == 0
                        and transport.trace_sink_error is None, 'collector unused originals')
            require(self.collector.meta._prereap_kind == 'bsdinfo-prereap'
                    and self.collector.meta._identity_boot == self.boot
                    and self.collector.meta._identity_uid == 503
                    and self.collector.meta._identity_parent == self.supervisor_identity['pid']
                    and callable(self.collector.meta._census_query)
                    and self.collector.meta._census_binding is self.collector.meta._census_query,
                    'collector exact metadata configuration')
            require(not self.collector.meta._identity_rows
                    and not self.collector.meta._acquired_argv
                    and not self.collector.meta._census_roles
                    and self.collector.meta._identity_interruption is None
                    and not self.collector.meta._identity_query_active,
                    'collector unused identity binding')
        for transport in (self.collector.trace, self.collector.meta):
            for name in ('popen', 'reader', 'set_blocking', 'writer',
                         'pause', 'sink', 'raw_sink', '_original_raw_sink', 'original_waiter'):
                value = getattr(transport, name)
                if (bindings is not None and transport is self.collector.trace
                        and name == 'original_waiter'):
                    transport._guard_trace_original_wait(self.guard)
                elif value is not None:
                    setattr(transport, name, self.guard.wrap(value))
            transport.selector = _Guarded(transport.selector, self.guard)
        if bindings is not None:
            for name, transport in (('trace', self.collector.trace), ('meta', self.collector.meta)):
                require(all(getattr(transport, key) is value for key, value in bindings[name].items()),
                        'collector captured callbacks after guarding')
        for name in ('reader', 'inventory_reader'):
            value = getattr(self.collector.observer, name)
            if value is not None:
                setattr(self.collector.observer, name, self.guard.wrap(value))
        seconds = lambda: self.now_ns()/NS
        self.collector.clock = seconds
        self.collector.trace.clock = self.collector.meta.clock = seconds
        self.collector.journal = self.guard.wrap(self.collector.journal)
        self.guard.call(self.collector.start, deepcopy(self.admitted))

    def collector_finish(self, deadline):
        require(self.collector is not None and not self.bound, 'collector finish one-shot')
        self.bound = True
        self.guard.call(self.collector.bind, deadline/NS)
        self.guard.call(self.collector.collect, deadline/NS)
        result = self.guard.call(self.collector.result)
        record = self.collector.trace.registry['trace']
        return CollectorEvidence(self.collector.start_ns, record['wait_ns'],
            record['eof_ns']['stdout'], record['eof_ns']['stderr'],
            result.bound and result.raw_valid and result.metadata_valid)

    def _collector_retention_known(self):
        records = list(self.collector.trace.registry.values()) + list(self.collector.meta.registry.values())
        processes = [row['process'] for row in records]
        return all(any(raw is process or raw is getattr(process, 'original', None)
                       for process in processes) for raw in self.retained_scopes['collector'])

    def collector_finalize(self, deadline):
        self.guard.check()
        if self.collector is None:
            return not self.selector_used
        require(type(self.collector) is Collector, 'exact collector settlement')
        if (self.collector.creation_attempted is False
                and not self.retained_scopes['collector']
                and not self.collector.trace.registry and not self.collector.meta.registry):
            return True
        settled = self.guard.call(self.collector.finalize, deadline/NS) is True
        return settled and self._collector_retention_known()

    def _sampler_retention_known(self):
        raw = self.retained_scopes['sampler']
        if not raw:
            return True
        acquisitions = getattr(self.sampling.registry, 'acquisitions', None)
        return type(acquisitions) is list and all(
            any(type(entry) is dict and item is entry.get('raw')
                for entry in acquisitions) for item in raw)

    def sampler_settled(self, deadline):
        self.guard.check()
        require(self.now_ns() < deadline, 'sampler settlement deadline')
        selected = self._selected_metadata()
        if selected is not None:
            return selected.settled()
        first = not self.sampling_attempted
        if type(self.sampling) is Sampling:
            first = (self.guard.call(self.sampling.registry.custody_settled) is True
                     and self._sampler_retention_known())
        second = self.guard.call(self.admission.registry.custody_settled) is True
        return first and second

    def final_receipt(self, snapshot, deadline):
        require(type(self.require_raw_guardian_roster) is bool
                and self.require_raw_guardian_roster is self._raw_guardian_roster_mode,
                'unchanged raw guardian roster mode')
        require(snapshot == self.keeper.snapshot and snapshot.stdout_eof
                and snapshot.stderr_eof and type(snapshot.wait_status) is int
                and self.owned_wait_receipt() is not None and self.ready_bytes is not None,
                'guardian original final custody')
        raw_pid, raw_status = self.owned_wait_receipt()
        require(raw_pid == self.original.pid and 0 <= raw_status <= 65535
                and ((os.WIFEXITED(raw_status) and raw_status & 255 == 0)
                     or (os.WIFSIGNALED(raw_status) and raw_status & 65280 == 0
                         and 0 < os.WTERMSIG(raw_status) < signal.NSIG))
                and os.waitstatus_to_exitcode(raw_status) == snapshot.wait_status,
                'guardian matching raw status')
        self.final_snapshot = snapshot
        reader = FinalReader(self.final_fd, expected_directory=self.final_directory,
            deadline_ns=deadline, filesystem=self.fs, now_ns=self.now_ns,
            recorder=self.recorder)
        self.final_reader = reader
        def capture(name, cap, attribute):
            result = reader(name, cap)
            setattr(self, attribute, result['data'])
            return result['data']
        final = self.guard.call(capture, 'held-final.json', 16384, 'final_bytes')
        retained = self.guard.call(capture, 'held-retained.json', 33554432, 'retained_bytes')
        self.final_decoded = decode_final_evidence(base=self.base, nonce=self.nonce, boot=self.boot,
            observer_sha256=self.observer_sha256, final_frame=snapshot.final_frame,
            final_bytes=final, retained_bytes=retained, ready_bytes=self.ready_bytes,
            require_raw_guardian_roster=self.require_raw_guardian_roster)
        return self.final_decoded
