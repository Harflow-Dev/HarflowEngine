"""Fixed wrapper phase and post-authentication original lane composition."""
from dataclasses import dataclass, replace

from .held_writer_committed_lane_bridge import CommittedLaneBridge
from .held_writer_inner_child import InnerChild
from .held_writer_lane_probe import StrictBuildProbe
from .held_writer_native_lane import NativeLanePorts
from .held_writer_owner_handoff import AuthResult, Classification, Handoff, InnerSpec, Ports
from .held_writer_owner_session import lane_process_identity
from .held_writer_phase_core import SourcePhase, require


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


class Phase(SourcePhase):
    def __init__(self, *, source, context, ports, admit, lane, envelope=None):
        require(type(lane) is AfterAuthenticationLane, 'wrapper_lane_selection')
        require(type(ports) is Ports, 'typed_phase')
        original_factory = ports.inner_spec
        selected = replace(ports, lane=lane,
            inner_spec=lambda context, auth: lane.issue(original_factory, context, auth))
        super().__init__(source=source, context=context, ports=selected,
                         admit=admit, envelope=envelope)
        self.lane = lane
        lane.bind(self.handoff)

    def enter(self):
        return self._admit('wrapper').wrapper()


def outer(phase):
    require(type(phase) is Phase, 'exact_wrapper_phase')
    return phase.enter()


def guardian(phase):
    require(False, 'unused_guardian_token')
