"""One-use local collector noncreation facts; no exporter or effect providers."""
from dataclasses import dataclass, fields
import re

from .held_writer_collector import Collector, CapturedTransport
from .held_writer_collector_original_receipts import OriginalReceiptTransport
from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
from .held_writer_host_connect import HostConnect
from .held_writer_held_trace_binding import HeldTraceBinding
from .held_writer_checkpoint import pair
from .held_writer_supervisor import Supervisor, Outcome, Ports
from .policy import CustodyError


def require(condition, reason):
    if not condition:
        raise CustodyError('collector_noncreation:' + reason)


@dataclass(frozen=True)
class NoCreationReceipt:
    route: str
    attempt: str
    nonce: str
    boot: str
    collector_attempted: bool


class NoCreation:
    """Bind the exact unused supervisor and host before their single attempt.

    produce only inspects retained local facts. It never invokes settlement,
    census, a recorder, a clock or acquisition. This is not release custody.
    """
    _METHODS = ('spawn', 'keeper_factory', 'ready', 'sample', 'fresh_gate',
                'collector_start', 'collector_finish', 'collector_finalize',
                'sampler_settled', 'final_receipt', 'observe_keeper')
    _ALIASES = ('spawn_factory', 'sampler_factory', 'collector_factory',
                'now_ns', 'guard', 'retained_scopes', 'factory_returns')

    def __init__(self, supervisor, host, *, attempt, held_trace_binding=None):
        require(type(attempt) is str
                and re.fullmatch('[0-9a-f]{32}', attempt) is not None,
                'packet_attempt')
        require(type(supervisor) is Supervisor and type(host) is HostConnect,
                'exact_context')
        require(not supervisor.used and supervisor._returned_outcome is None
                and supervisor._collector_noncreation_bound is False
                and host.selector_used is False and host.collector is None
                and not host.retained_scopes['collector']
                and 'collector' not in host.factory_returns, 'unused_context')
        require(held_trace_binding is None or type(held_trace_binding) is HeldTraceBinding,
                'exact_held_trace_binding')
        self.trace_binding = held_trace_binding
        self.base_ports = None
        if held_trace_binding is not None:
            b = held_trace_binding
            require(all(getattr(b, name) is False for name in
                        ('fresh_attempted', 'start_attempted', 'finish_attempted',
                         'pair_attempted'))
                    and all(getattr(b, name) is None for name in
                            ('collector', 'before', 'after', 'proof')),
                    'unused_held_trace_binding')
            self.base_ports = b.original_ports
        self.supervisor, self.host = supervisor, host
        self.ports = supervisor.p
        self.aliases = tuple(getattr(host, name) for name in self._ALIASES)
        self.boot, self.nonce = supervisor.boot, supervisor.nonce
        self.attempt = attempt
        self.used = False
        self._binding()
        supervisor._collector_noncreation_bound = True

    def _binding(self):
        s, h = self.supervisor, self.host
        require(s.p is self.ports and type(s.p) is Ports, 'original_ports')
        require(all(getattr(h, name) is value for name, value
                    in zip(self._ALIASES, self.aliases)), 'host_alias_changed')
        base = s.p if self.trace_binding is None else self._trace_ports()
        for name in self._METHODS:
            method = getattr(base, name)
            require(getattr(method, '__self__', None) is h
                    and getattr(method, '__func__', None) is getattr(HostConnect, name)
                    and name not in h.__dict__, 'exact_host_port:' + name)
        require(s.p.now_ns is h.now_ns and s.boot == h.boot == self.boot
                and s.nonce == h.nonce == self.nonce
                and type(self.boot) is str and re.fullmatch(
                    '[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}',
                    self.boot) is not None
                and type(self.nonce) is str
                and re.fullmatch('[0-9a-f]{32}', self.nonce) is not None,
                'guardian_case_binding')

    @staticmethod
    def _method(method, owner, name):
        return (getattr(method, '__self__', None) is owner
                and getattr(method, '__func__', None) is getattr(type(owner), name)
                and name not in vars(owner))

    def _trace_ports(self):
        b, h, active = self.trace_binding, self.host, self.ports
        require(type(b) is HeldTraceBinding and type(self.base_ports) is Ports
                and b._ports is b.original_ports is self.base_ports
                and b.host is h and b.guard is h.guard
                and b.now_ns is h.now_ns and self.base_ports.now_ns is h.now_ns,
                'original_held_trace_ports')
        require(self.base_ports.pair is pair, 'original_checkpoint_pair')
        wrapped = {'fresh_gate': '_fresh', 'collector_start': '_start',
                   'collector_finish': '_finish', 'pair': 'pair'}
        for field in fields(Ports):
            name = field.name
            if name in wrapped:
                require(self._method(getattr(active, name), b, wrapped[name]),
                        'exact_held_trace_port:' + name)
            else:
                require(getattr(active, name) is getattr(self.base_ports, name),
                        'unchanged_held_trace_port:' + name)
        return self.base_ports

    @staticmethod
    def _empty_transport(transport):
        require(type(transport) in (CapturedTransport, OriginalReceiptTransport, OwnedMetadataIdentityTransport),
                'exact_transport')
        require(not transport.registry and not transport.wait_uncertain
                and transport.loss is None and transport.journal_failed is False
                and not transport.events and not transport.records
                and not transport.raw and not transport.control_sent
                and transport.metadata_role is None and transport.metadata_serial == 0
                and transport.record_overflow == 0 and transport.sink_records == 0
                and transport.sink_bytes == 0 and transport.trace_sink_error is None,
                'transport_not_unused')
        if type(transport) in (OriginalReceiptTransport, OwnedMetadataIdentityTransport):
            require(transport.acquisition_unknown is False
                    and not transport.retained_originals and not transport.retained_waiters
                    and not transport._waiter_bindings and not transport._wait_unknown
                    and not transport._receipts and not transport._bindings
                    and transport._read_context is None, 'sticky_original_acquisition')

        if type(transport) is OwnedMetadataIdentityTransport:
            require(not transport._acquired_argv and not transport._census_roles
                    and not transport._identity_rows
                    and transport._identity_interruption is None
                    and transport._identity_query_active is False,
                    'sticky_identity_acquisition')

    def produce(self, outcome):
        require(not self.used, 'one_shot')
        self.used = True
        self._binding()
        s, h = self.supervisor, self.host
        require(type(outcome) is Outcome and outcome is s._returned_outcome
                and s.used is True and outcome.kind == 'adverse_settled'
                and outcome.original is s.original is h.original
                and outcome.original is not None
                and outcome.keeper is s.keeper is h.keeper
                and outcome.keeper is not None
                and outcome.pipes is s.pipes
                and outcome.collector_attempted is s.attempted
                and h.guard.original is None and not s.interrupted,
                'original_settled_outcome')
        require(not h.retained_scopes['collector'], 'factory_acquisition_retained')
        if outcome.collector_attempted is False:
            require(h.selector_used is False and h.collector is None
                    and 'collector' not in h.factory_returns, 'selection_not_absent')
            route = 'no_selection'
        else:
            require(outcome.collector_attempted is True and h.selector_used is True
                    and type(h.collector) is Collector
                    and h.factory_returns.get('collector') is h.collector,
                    'known_factory_return')
            c = h.collector
            require(c.creation_attempted is False and not getattr(c, 'input_uncertain', False)
                    and c.trace is not c.meta
                    and c.trace.now_ns is h.now_ns and c.meta.now_ns is h.now_ns,
                    'pre_acquisition_binding')
            if isinstance(c.meta, OwnedMetadataIdentityTransport):
                Collector.validate_original_bindings(c.trace, c.meta,
                    getattr(c, 'original_bindings', None), h.now_ns)
                require(c.original_bindings['guard'] is h.guard
                        and c.meta._prereap_kind == 'bsdinfo-prereap'
                        and c.meta._identity_boot == h.boot
                        and c.meta._identity_uid == 503
                        and c.meta._identity_parent == h.supervisor_identity['pid']
                        and callable(c.meta._census_query)
                        and c.meta._census_binding is c.meta._census_query,
                        'exact_metadata_configuration')
            self._empty_transport(c.trace)
            self._empty_transport(c.meta)
            require(c.trace.registry is not c.meta.registry, 'independent_registries')
            route = 'pre_acquisition'
        return NoCreationReceipt(route, self.attempt, self.nonce, self.boot,
                                 outcome.collector_attempted)
