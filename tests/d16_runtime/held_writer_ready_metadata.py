"""Authenticated readiness assembly for the selected healthy metadata originals."""
from copy import deepcopy
from dataclasses import dataclass

from .held_writer_sampler import Sampler
from .held_writer_sampler_system import SamplerSystem
from .held_writer_fresh_admission import FreshAdmission
from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
from .pid_trace_kernel import argv as kernel_argv
from .policy import CustodyError


def require(value, reason):
    if not value:
        raise CustodyError(reason)


@dataclass(frozen=True)
class ReadyMetadataPorts:
    """prepare(read, snapshot, guard, clock, deadline) -> Sampler.

    ordinary(sampler, pins, guard, clock, deadline, retain) -> Sampling.
    fresh(pins, supervisor, guard, raw_clock, deadline, retain) -> Admission.
    The prepare callback has no acquisition or retention authority.
    """
    prepare: object
    ordinary: object
    fresh: object
    kernel_reader: str
    executables: tuple


class ReadyMetadata:
    def __init__(self, host, ports):
        require(type(ports) is ReadyMetadataPorts
                and all(callable(x) for x in (ports.prepare, ports.ordinary, ports.fresh)),
                'exact ready metadata ports')
        require(type(ports.kernel_reader) is str and ports.kernel_reader.startswith('/')
                and '\x00' not in ports.kernel_reader
                and type(ports.executables) is tuple and len(ports.executables) == 3
                and all(type(row) is tuple and len(row) == 2 for row in ports.executables)
                and tuple(row[0] for row in ports.executables) == ('owner', 'writer', 'fake')
                and all(type(row[1]) is str and row[1].startswith('/')
                        and '\x00' not in row[1] for row in ports.executables),
                'ready metadata fixed manifest pins')
        self.host, self.ports = host, ports
        self.prepare_attempted = self.ordinary_attempted = self.fresh_attempted = False
        self.prepared_return = self.ordinary_return = self.fresh_return = None
        self.sampling = self.admission = self.binding = None

    def bind(self, read, snapshot, deadline):
        from .held_writer_host_connect import Sampling, Admission
        h = self.host
        require(not self.prepare_attempted and 'fresh' in h.retained_scopes,
                'ready metadata one-shot scope')
        self.prepare_attempted = True
        def prepare():
            result = self.ports.prepare(read, snapshot, h.guard, h.now_ns, deadline)
            self.prepared_return = result
            return result
        sampler = h.guard.call(prepare)
        require(type(sampler) is Sampler and sampler.role_probe is None
                and sampler.metadata is None and sampler.now_ns is h.now_ns
                and sampler.read_named is read and sampler.keeper_snapshot is snapshot
                and sampler.recorder is h.recorder and sampler.base == h.base
                and sampler.boot == h.boot and sampler.nonce == h.nonce
                and sampler.executables == dict(self.ports.executables),
                'prepared original sampler')
        h.guard.call(sampler.admit)
        self.pinned = deepcopy(sampler.pinned)
        self.executables = deepcopy(sampler.executables)
        ordinary = self._bind_ordinary(sampler, deadline)
        system, io = ordinary.registry, ordinary.registry._io
        self.fresh_attempted = True
        admission = h._factory('fresh', self._fresh, deepcopy(self.pinned),
            deepcopy(h.supervisor_identity), h.guard, h.keeper_now_ns, deadline)
        require(type(admission) is Admission and type(admission.registry) is FreshAdmission,
                'ready fresh originals')
        provider = admission.registry
        options = provider._options
        require(options['pinned'] == self.pinned
                and options['supervisor'] == h.supervisor_identity
                and options['boot'] == h.boot and options['now_ns'] is h.keeper_now_ns
                and options['kernel_reader'] == self.ports.kernel_reader
                and tuple(kernel_argv(options['kernel_reader'])) == system.kernel
                and provider.registry is None and provider._host_binding is None
                and getattr(admission.probe, '__self__', None) is provider
                and getattr(admission.probe, '__func__', None) is FreshAdmission.probe,
                'ready fresh original scope')
        h.guard.call(provider.bind_host, h.guard, h.keeper_now_ns,
            h.supervisor_identity['pid'], h.boot)
        require(not h.retained_scopes['fresh'] and not provider.inputs
                and provider.registry is not io and provider.registry is not system,
                'ready independent fresh scope')
        self.admission = admission
        h.admission, h._fresh_provider = admission, provider
        self.binding = (sampler, system, io, provider, provider.registry,
                        sampler.role_probe, sampler.metadata, admission.probe,
                        h.retained_scopes['sampler'], h.retained_scopes['fresh'])
        self.scope = (deepcopy(h.supervisor_identity), h.guard, h.now_ns,
                      h.keeper_now_ns, system.kernel, system.lsof,
                      sampler.read_named, sampler.keeper_snapshot, sampler.recorder)
        self.fresh_bindings = dict(provider._callbacks)
        self.io_bindings = {key: getattr(io, key) for key in
            ('_wait_factory', '_native_reader', '_metadata_query', '_census_query')}
        self.check()
        return ordinary

    def _bind_ordinary(self, sampler, deadline):
        from .held_writer_host_connect import Sampling
        h = self.host
        self.ordinary_attempted = h.sampling_attempted = True
        ordinary = h._factory('sampler', self._ordinary, sampler,
            deepcopy(self.pinned), h.guard, h.now_ns, deadline)
        require(type(ordinary) is Sampling and ordinary.sampler is sampler
                and type(ordinary.registry) is SamplerSystem, 'ready ordinary originals')
        system = ordinary.registry
        io = system._io
        root = self.pinned['state_root']
        binding = self.pinned['binding']
        output = (root+'/private-payload/'+binding['generation']+'/'+binding['task']
                  +'/'+binding['attempt']+'/stdout.raw')
        expected_lsof = ('/usr/sbin/lsof', '-a', '-p',
            str(self.pinned['roles']['writer']['pid']), '-F0pfaDin', '-nP', '--', output)
        require(type(io) is OwnedMetadataIdentityTransport
                and system.actual_originals is True and system.now_ns is h.now_ns
                and system.pinned == self.pinned and system.boot == h.boot
                and io._identity_parent == h.supervisor_identity['pid']
                and io._identity_boot == h.boot and io._identity_uid == 503
                and io._prereap_kind == 'bsdinfo-prereap'
                and system.kernel == tuple(kernel_argv(self.ports.kernel_reader))
                and system.lsof == expected_lsof and system.output == output
                and not system.acquisitions and not system.operations
                and not system.requests and not system.native_records
                and not h.retained_scopes['sampler'] and not io.registry,
                'ready ordinary empty scope')
        self._pristine_ordinary(system)
        require(sampler.role_probe is None and sampler.metadata is None,
                'ready sampler ports already installed')
        sampler.role_probe, sampler.metadata = system.role_probe, system.metadata
        self.sampling = ordinary
        return ordinary

    @staticmethod
    def _pristine_ordinary(system):
        io = system._io
        require(not system.blocked and system.interruption is None
                and system._operation is None and not system._raw_recorded
                and not io.retained_originals and not io.retained_waiters
                and not io.acquisition_unknown and not io._waiter_bindings
                and not io._wait_unknown and not io._receipts and not io._bindings
                and io._read_context is None and not io.wait_uncertain
                and io.loss is None and io.journal_failed is False
                and not io.events and not io.records and not io.raw
                and not io.control_sent and io.metadata_role is None
                and io.metadata_serial == 0 and io.record_overflow == 0
                and io.sink_records == 0 and io.sink_bytes == 0
                and io.trace_sink_error is None and not io._identity_rows
                and not io._acquired_argv and not io._census_roles
                and io._identity_interruption is None and not io._identity_query_active
                and io._census_query is io._census_binding,
                'ready ordinary pristine originals')

    def _ordinary(self, *args):
        self.ordinary_return = self.ports.ordinary(*args)
        return self.ordinary_return

    def _fresh(self, *args):
        self.fresh_return = self.ports.fresh(*args)
        return self.fresh_return

    def check(self):
        from .held_writer_host_connect import Sampling, Admission
        h = self.host
        require(self.binding is not None and type(self.sampling) is Sampling
                and type(self.admission) is Admission, 'ready metadata incomplete')
        sampler, system, io, fresh, fresh_io, probe, metadata, admission_probe, raw, fresh_raw = self.binding
        require(h._ready_metadata_ports is self.ports and h.sampling is self.sampling
                and h.admission is self.admission and h._fresh_provider is fresh
                and self.sampling.sampler is sampler and self.sampling.registry is system
                and system._io is io and self.admission.registry is fresh
                and fresh.registry is fresh_io and fresh.transport is fresh_io
                and type(io) is OwnedMetadataIdentityTransport
                and type(fresh_io) is OwnedMetadataIdentityTransport
                and h.retained_scopes.get('sampler') is raw
                and h.retained_scopes.get('fresh') is fresh_raw
                and raw is not fresh_raw and system is not fresh and io is not fresh_io
                and sampler.pinned == self.pinned and system.pinned == self.pinned
                and sampler.executables == self.executables == dict(self.ports.executables)
                and sampler.role_probe is probe and sampler.metadata is metadata
                and getattr(probe, '__self__', None) is system
                and getattr(probe, '__func__', None) is SamplerSystem.role_probe
                and getattr(metadata, '__self__', None) is system
                and getattr(metadata, '__func__', None) is SamplerSystem.metadata
                and self.admission.probe is admission_probe
                and getattr(admission_probe, '__self__', None) is fresh
                and getattr(admission_probe, '__func__', None) is FreshAdmission.probe
                and sampler.now_ns is h.now_ns and system.now_ns is h.now_ns,
                'ready metadata binding changed')
        inner, guard, clock, raw_clock, kernel, lsof, read, snapshot, recorder = self.scope
        require(h.supervisor_identity == inner and h.guard is guard
                and h.now_ns is clock and h.keeper_now_ns is raw_clock
                and sampler.read_named is read and sampler.keeper_snapshot is snapshot
                and sampler.recorder is recorder and system.kernel == kernel
                and system.lsof == lsof and system.boot == h.boot
                and kernel == tuple(kernel_argv(self.ports.kernel_reader))
                and io._identity_parent == inner['pid'] and io._identity_boot == h.boot
                and io._identity_uid == 503 and io._prereap_kind == 'bsdinfo-prereap'
                and all(getattr(io, key) is value for key, value in self.io_bindings.items())
                and fresh.now_ns is raw_clock and fresh.guard is guard
                and all(getattr(fresh_io, key) is value
                        for key, value in self.fresh_bindings.items())
                and fresh._options['pinned'] == self.pinned
                and fresh._options['supervisor'] == inner
                and fresh._options['kernel_reader'] == self.ports.kernel_reader
                and tuple(kernel_argv(fresh._options['kernel_reader'])) == kernel,
                'ready metadata custody scope changed')
        fresh._subject_scope()
        require(fresh._host_binding == (h.guard, h.keeper_now_ns,
            h.supervisor_identity['pid'], h.boot), 'ready fresh host changed')

    @staticmethod
    def retained(raw, acquisitions):
        if type(raw) is not list or type(acquisitions) is not list:
            return False
        originals = [entry.get('raw') for entry in acquisitions if type(entry) is dict]
        return (len(originals) == len(acquisitions) == len(raw)
                and all(item is not None for item in originals)
                and len({id(item) for item in raw}) == len(raw)
                and all(sum(item is original for original in originals) == 1 for item in raw))

    def settled(self):
        if self.binding is None:
            return False
        self.check()
        h = self.host
        system, fresh = self.sampling.registry, self.admission.registry
        raw, fresh_raw = h.retained_scopes['sampler'], h.retained_scopes['fresh']
        return (not any(a is b for a in raw for b in fresh_raw)
                and self.retained(raw, system.acquisitions)
                and self.retained(fresh_raw, fresh.acquisitions)
                and h.guard.call(system.custody_settled) is True
                and h.guard.call(fresh.custody_settled) is True)
