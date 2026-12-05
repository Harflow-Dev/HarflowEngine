"""Real collector evidence and clock schedule for the guardian chronology join."""
from dataclasses import replace
from functools import lru_cache

import test_d16_held_writer_committed_guardian_adoption as adoption_tests
import held_writer_settled_fixture as settled

from d16_runtime.held_writer_committed_collector import Binding
from d16_runtime.held_writer_committed_collector_producer import produce_witness
from d16_runtime import held_writer_committed_trace_observation as trace_observation
from d16_runtime.held_writer_committed_trace_wire import encode


READY = 10_000_000_000
SCHEDULE = dict(spawn_before_ns=8_000_000_000,
    spawn_after_ns=9_000_000_000, ready_ns=READY,
    ready_received_ns=READY + 10_000_000, final_received_ns=READY + 102_000_000,
    stdout_eof_ns=READY + 110_000_000, stderr_eof_ns=READY + 111_000_000,
    wait_before_ns=READY + 120_000_000, wait_after_ns=READY + 121_000_000)


@lru_cache(maxsize=1)
def _trace_material():
    source, _, creation, _, _, _, _, _, _, _, _ = adoption_tests._record_fixture()
    binding = source.binding
    context_binding = Binding(binding.packet_sha256, binding.lane_nonce,
        creation.attempt, binding.boot, creation.case_nonce)
    run = settled.build_run()
    structural = replace(run.pins.trace_structural, binding=context_binding)
    witness = produce_witness(run.host.collector, structural_pins=structural,
                              replay_pins=run.pins.trace_replay)
    args = dict(run.trace_args, collector_witness=witness)
    raw = encode(**args)
    return raw, structural, run.pins.trace_replay


def trace_for_adoption():
    """Return fixed authentic collector bytes and pins for all chronology cases."""
    raw, structural, replay = _trace_material()
    trace = trace_observation.decode(raw, structural_pins=structural,
                                     replay_pins=replay)
    return dict(raw=raw, structural_pins=structural,
        replay_pins=replay, decoded=trace)
