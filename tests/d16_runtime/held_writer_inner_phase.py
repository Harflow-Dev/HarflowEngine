"""Fixed inner phase; wrapper lane and guardian effects are not imported."""
from .held_writer_phase_core import SourcePhase, require


class Phase(SourcePhase):
    def enter(self):
        return self._admit('inner').inner(self.envelope)


def outer(phase):
    require(type(phase) is Phase, 'exact_inner_phase')
    return phase.enter()


def guardian(phase):
    require(False, 'unused_guardian_token')
