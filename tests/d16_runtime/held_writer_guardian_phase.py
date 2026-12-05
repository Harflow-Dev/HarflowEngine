"""Fixed guardian phase using the reviewed original run_bound protocol."""
from .held_guardian_system_core import run_bound
from .held_writer_owner_handoff import _envelope
from .held_writer_phase_core import SourcePhase, require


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


class Phase(SourcePhase):
    def __init__(self, *, source, context, ports, admit, envelope=None,
                 guardian_arguments=()):
        arguments = _guardian_configuration('guardian', guardian_arguments)
        super().__init__(source=source, context=context, ports=ports,
                         admit=admit, envelope=envelope)
        self.guardian_arguments = arguments

    def enter(self):
        # Retain sticky consumption even if fixed argument validation refuses.
        require(not self.used, 'fixed_phase_once')
        self.used = True
        g = self.handoff
        _guardian_configuration('guardian', self.guardian_arguments)
        admitted = g.call(self.admit, self.source, 'guardian', g.context, self.envelope)
        require(admitted is self.source, 'original_admitted_source')
        g._start()
        require(_envelope(self.envelope, g.context), 'data_only_guardian_envelope')
        g._gate(g.call(g.ports.guardian_gate, g.context, self.envelope))
        return g.call(run_bound, **dict(self.guardian_arguments))


def outer(phase):
    require(False, 'unused_outer_token')


def guardian(phase):
    require(type(phase) is Phase, 'exact_guardian_phase')
    return phase.enter()
