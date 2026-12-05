"""Independent committed trace reader with canonical collector replay."""
from dataclasses import dataclass
import hashlib

from .held_writer_committed_collector_wire import _canonical
from .held_writer_committed_collector_witness import decode as decode_witness
from .held_writer_trace_row import ClockPoint
from .held_writer_committed_trace_wire import (
    CAP, SCHEMA, require, _load, _fields, encode,
)


@dataclass(frozen=True)
class Decoded:
    collector: object
    clock_before: ClockPoint
    clock_after: ClockPoint
    sample_sha256: tuple
    ready_ns: int
    collector_start_ns: int
    close_started_ns: int
    close_completed_ns: int
    close_reason: str
    close_error: object
    close_error_ns: object
    sha256: str


def decode(raw, *, structural_pins, replay_pins):
    value = _load(raw)
    before, after = _fields(value)
    collector = decode_witness(_canonical(value['collector_witness']),
        structural_pins=structural_pins, replay_pins=replay_pins)
    structural = value['collector_witness']['structural']
    require(value['ready_ns'] == structural['ready_ns'] == replay_pins.ready_ns
            and value['collector_start_ns'] == structural['start_ns'], 'collector_link')
    return Decoded(collector, before, after, tuple(value['sample_sha256']),
        *(value[name] for name in ('ready_ns', 'collector_start_ns', 'close_started_ns',
          'close_completed_ns', 'close_reason', 'close_error', 'close_error_ns')),
        hashlib.sha256(raw).hexdigest())
