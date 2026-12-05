"""Legacy bound guardian API over the shared effects and custody implementation."""
import threading
from . import case, output_capture
from .held_guardian import Guardian
from .held_guardian_system_core import (
    SystemEffects as _SystemEffects, BoundHost, preflight, publish, _run_bound,
)


class SystemEffects(_SystemEffects):
    checkpoint = staticmethod(output_capture.checkpoint)


def run_bound(spec_path, *, expected_parent, expected_boot, prespawn_ns,
              expected_groups, effects, load_spec=case.load_spec,
              guardian_factory=Guardian, host_factory=BoundHost, hold_factory=threading.Event):
    """Historical hookable entry retaining the mounted spec policy."""
    return _run_bound(spec_path, expected_parent=expected_parent,
        expected_boot=expected_boot, prespawn_ns=prespawn_ns,
        expected_groups=expected_groups, effects=effects, load_spec=load_spec,
        guardian_factory=guardian_factory, host_factory=host_factory,
        hold_factory=hold_factory)
