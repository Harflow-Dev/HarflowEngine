"""Pure chronology join of authenticated guardian and checked trace evidence.

Call only with artifacts independently obtained from the current authenticated
adoption lease. This semantic check supplies no process or lane authority.
"""
from .held_writer_committed_collector_wire import ReplayPins
from .held_writer_committed_guardian import GuardianAuthority, GuardianTiming
from .held_writer_committed_trace_observation import Decoded
from .held_writer_lane import OriginalWait
from .held_writer_supervisor import FinalReceipt
from .policy import CustodyError


def _require(value, reason):
    if not value:
        raise CustodyError('guardian_chronology:' + reason)


def verify_healthy_guardian_timing(guardian, trace, *, replay_pins):
    """Join decoded evidence without decoding again or granting release authority."""
    _require(type(guardian) is GuardianAuthority
             and type(guardian.final_receipt) is FinalReceipt
             and guardian.final_receipt.qualification_candidate is True
             and type(guardian.original_wait) is OriginalWait
             and type(guardian.original_wait.raw_status) is int
             and guardian.original_wait.raw_status == 0
             and type(guardian.timing) is GuardianTiming
             and type(guardian.timing.faults) is tuple
             and guardian.timing.faults == (), 'guardian_health')
    timing = guardian.timing
    _require(type(replay_pins) is ReplayPins
             and type(timing.spawn_after_ns) is int
             and type(replay_pins.guardian_spawn_after_ns) is int
             and timing.spawn_after_ns == replay_pins.guardian_spawn_after_ns,
             'spawn_after')
    _require(type(trace) is Decoded
             and type(timing.ready_ns) is int
             and type(trace.ready_ns) is int
             and type(replay_pins.ready_ns) is int
             and timing.ready_ns == trace.ready_ns == replay_pins.ready_ns, 'ready')
    # The trace decoder already checks requested close, absent errors, internal
    # close ordering and the READY +70 s bound. Join only the guardian receipts.
    _require(all(type(value) is int for value in
                 (timing.ready_received_ns, trace.close_started_ns,
                  trace.close_completed_ns, timing.final_received_ns))
             and timing.ready_received_ns <= trace.close_started_ns
             and trace.close_completed_ns <= timing.final_received_ns, 'close_order')
