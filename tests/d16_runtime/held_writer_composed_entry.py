"""Compatibility construction API for fake callers of the split fixed phases.

Active role sources never import this aggregator. Lane types live in the wrapper
phase; guardian execution lives in the guardian phase. Test patches must target
those defining modules rather than obsolete aggregator implementation symbols.
"""
from . import held_writer_guardian_phase as guardian_phase
from . import held_writer_inner_phase as inner_phase
from . import held_writer_wrapper_phase as wrapper_phase
from .held_writer_phase_core import require
from .held_writer_wrapper_phase import LaneBinding, LanePorts, AfterAuthenticationLane


def Phase(*, role, source, context, ports, admit, envelope=None,
          lane=None, guardian_arguments=()):
    """Construct the exact fixed role class without duplicating orchestration."""
    require(role in ('wrapper', 'inner', 'guardian'), 'typed_phase')
    require((type(lane) is AfterAuthenticationLane if role == 'wrapper'
             else lane is None), 'wrapper_lane_selection')
    arguments = guardian_phase._guardian_configuration(role, guardian_arguments)
    common = dict(source=source, context=context, ports=ports, admit=admit,
                  envelope=envelope)
    if role == 'wrapper':
        return wrapper_phase.Phase(**common, lane=lane)
    if role == 'inner':
        return inner_phase.Phase(**common)
    return guardian_phase.Phase(**common, guardian_arguments=arguments)


def wrapper_entry(phase):
    return wrapper_phase.outer(phase)


def inner_entry(phase):
    return inner_phase.outer(phase)


def guardian_entry(phase):
    return guardian_phase.guardian(phase)
