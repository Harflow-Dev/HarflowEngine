"""Injected phase composition for the held healthy observation.

There are no host defaults or executable selectors. Fixed packet assembly must
supply independently admitted source objects and all external operations. This
module keeps actual Handoff, original-child and committed-lane sequencing.
"""
from dataclasses import dataclass, replace

from .held_guardian_system import run_bound
from .held_writer_committed_lane_bridge import CommittedLaneBridge
from .held_writer_inner_child import InnerChild
from .held_writer_lane_probe import StrictBuildProbe
from .held_writer_native_lane import NativeLanePorts
from .held_writer_owner_handoff import (
    AuthResult, Classification, Context, Handoff, InnerSpec, Ports, _envelope,
)
from .held_writer_owner_session import lane_process_identity
from .policy import CustodyError


def require(value, reason):
    if not value:
        raise CustodyError('composed_entry_' + reason)


def unselected_cache_candidate(context, result):
    """No installed-source cache-refusal authority is selected in this packet."""
    return None


@dataclass(frozen=True)
class LaneBinding:
    outer: object
    registered_boot: str
    label: str
    packet: str
    nonce: str
    attempt: str
    launch: object
    expected_executable: str
    deadline_ns: int
    clock_domain: str
    workspace: object
    private: object


@dataclass(frozen=True)
class LanePorts:
    child: object
    filesystem: object
    timestamp: object
    probe: object
    artifact_io_provider: object
    authenticate_artifacts: object
    now_ns: object
    sleep: object


class AfterAuthenticationLane:
    """Construct adapters only for the exact spec issued after original auth.

    probe is an immutable tuple of named StrictBuildProbe constructor arguments;
    its leaf callbacks are separately bound by the packet assembler. Originals
    remain reachable here even when construction or execution refuses.
    """
    def __init__(self, binding, ports):
        require(type(binding) is LaneBinding and type(ports) is LanePorts,
                'typed_lane_configuration')
        require(type(ports.probe) is tuple
                and all(type(p) is tuple and len(p) == 2 and type(p[0]) is str
                        for p in ports.probe)
                and len(dict(ports.probe)) == len(ports.probe), 'fixed_probe_arguments')
        self.binding, self.ports = binding, ports
        self.guard = self.spec = self.child = self.native = self.probe = self.bridge = None
        self.used = False
        self.issued = None

    def issue(self, factory, context, authentication):
        require(self.guard is not None and self.issued is None and not self.used,
                'single_spec_issuance')
        require(context is self.guard.context
                and authentication is self.guard.authentication,
                'original_spec_issuance')
        self.issued = self.guard.call(factory, context, authentication)
        return self.issued

    def bind(self, guard):
        require(type(guard) is Handoff and self.guard is None and not guard.used,
                'fresh_wrapper_guard')
        self.guard = guard

    def __call__(self, spec):
        require(not self.used, 'lane_factory_consumed')
        self.used = True
        g, b, p = self.guard, self.binding, self.ports
        require(type(g) is Handoff, 'bound_wrapper_guard')
        g.check_interruption()
        require(g.used and g.validated_context and g.lane_attempted
                and spec is self.issued
                and type(spec) is InnerSpec and spec.context is g.context
                and type(g.authentication) is AuthResult
                and spec.authentication is g.authentication
                and g.authentication.classification is Classification.ACCEPTED,
                'after_original_authentication')
        self.spec = spec
        self.child = InnerChild(spec=spec, authentication=g.authentication,
            context=g.context, outer=b.outer, registered_boot=b.registered_boot,
            label=b.label, packet=b.packet, nonce=b.nonce, guard=g, ports=p.child,
            launch=b.launch, expected_executable=b.expected_executable,
            deadline_ns=b.deadline_ns, clock_domain=b.clock_domain)
        self.native = NativeLanePorts(p.filesystem, b.workspace, b.private,
            lane_process_identity(b.outer.identity), b.label, p.timestamp)
        self.probe = StrictBuildProbe(**dict(p.probe))
        self.bridge = CommittedLaneBridge(spec=spec, context=g.context, guard=g,
            outer=b.outer, native=self.native, child=self.child, probe=self.probe,
            attempt=b.attempt, artifact_io_provider=p.artifact_io_provider,
            authenticate_artifacts=p.authenticate_artifacts, now_ns=p.now_ns,
            deadline_ns=b.deadline_ns, sleep=p.sleep, clock_domain=b.clock_domain)
        return g.call(self.bridge, spec)


def _guardian_configuration(role, arguments):
    require(type(arguments) is tuple
            and all(type(item) is tuple and len(item) == 2
                    and type(item[0]) is str for item in arguments),
            'typed_guardian_arguments')
    names = tuple(item[0] for item in arguments)
    expected = {'spec_path', 'expected_parent', 'expected_boot', 'prespawn_ns',
                'expected_groups', 'effects'} if role == 'guardian' else set()
    require(len(set(names)) == len(names) and set(names) == expected,
            'fixed_guardian_arguments')
    return arguments


class Phase:
    """One fixed phase with independent source admission and Handoff ownership.

    admit(source, role, context, envelope) is the mandatory existing packet
    source/envelope admission adapter. It must positively return the exact
    admitted source object, rather than a truthy replacement.
    """
    def __init__(self, *, role, source, context, ports, admit, envelope=None,
                 lane=None, guardian_arguments=()):
        require(role in ('wrapper', 'inner', 'guardian') and source is not None
                and type(context) is Context and type(ports) is Ports
                and callable(admit), 'typed_phase')
        require((type(lane) is AfterAuthenticationLane if role == 'wrapper'
                 else lane is None), 'wrapper_lane_selection')
        guardian_arguments = _guardian_configuration(role, guardian_arguments)
        self.role, self.source, self.admit = role, source, admit
        self.envelope, self.guardian_arguments = envelope, guardian_arguments
        selected = replace(ports, cache_candidate=unselected_cache_candidate)
        if role == 'wrapper':
            original_factory = selected.inner_spec
            selected = replace(selected, lane=lane,
                inner_spec=lambda context, auth: lane.issue(original_factory, context, auth))
        self.handoff = Handoff(selected, context)
        self.lane = lane
        if lane is not None:
            lane.bind(self.handoff)
        self.used = False

    def enter(self, role):
        require(not self.used and role == self.role, 'fixed_phase_once')
        self.used = True
        g = self.handoff
        _guardian_configuration(role, self.guardian_arguments)
        admitted = g.call(self.admit, self.source, role, g.context, self.envelope)
        require(admitted is self.source, 'original_admitted_source')
        if role == 'wrapper':
            return g.wrapper()
        if role == 'inner':
            return g.inner(self.envelope)
        # run_bound owns guardian publication and unresolved-custody holding;
        # using Handoff.guardian would bypass that reviewed outer protocol.
        g._start()
        require(_envelope(self.envelope, g.context), 'data_only_guardian_envelope')
        g._gate(g.call(g.ports.guardian_gate, g.context, self.envelope))
        return g.call(run_bound, **dict(self.guardian_arguments))


def wrapper_entry(phase):
    require(type(phase) is Phase, 'exact_wrapper_phase')
    return phase.enter('wrapper')


def inner_entry(phase):
    require(type(phase) is Phase, 'exact_inner_phase')
    return phase.enter('inner')


def guardian_entry(phase):
    require(type(phase) is Phase, 'exact_guardian_phase')
    return phase.enter('guardian')
