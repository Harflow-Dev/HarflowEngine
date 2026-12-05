"""Shared source admission for the three separately captured fixed roles."""
from dataclasses import replace

from .held_writer_owner_handoff import Context, Handoff, Ports
from .policy import CustodyError


def require(value, reason):
    if not value:
        raise CustodyError('composed_entry_' + reason)


def unselected_cache_candidate(context, result):
    """No installed-source cache-refusal authority is selected in this packet."""
    return None


class SourcePhase:
    """Retain the exact admitted source and consume entry before admission."""
    def __init__(self, *, source, context, ports, admit, envelope=None):
        require(source is not None and type(context) is Context
                and type(ports) is Ports and callable(admit), 'typed_phase')
        self.source, self.admit, self.envelope = source, admit, envelope
        self.handoff = Handoff(replace(ports, cache_candidate=unselected_cache_candidate), context)
        self.used = False

    def _admit(self, role):
        require(not self.used, 'fixed_phase_once')
        self.used = True
        g = self.handoff
        admitted = g.call(self.admit, self.source, role, g.context, self.envelope)
        require(admitted is self.source, 'original_admitted_source')
        return g
