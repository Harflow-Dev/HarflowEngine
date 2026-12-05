"""Pure held-row comparison of authenticated, adapter-supplied original facts.

This module neither authenticates a serialized caller nor captures processes.
The adapter must derive OriginalCapture from the original receipt transport.
"""
from dataclasses import dataclass
import hashlib
from datetime import date, datetime, timedelta, timezone

from . import held_writer_checkpoint as checkpoint
from .held_writer_collector_turn import PREFIX
from .pid_trace_decode import decode_row
from .pid_trace_host import Framer, tracer_chain
from .policy import CustodyError

DRIFT_US = 1000
DAY_US = 86_400_000_000


@dataclass(frozen=True)
class ClockPoint:
    monotonic_before_us: int
    wall_us: int  # Unix epoch microseconds; offset maps the printed local clock
    monotonic_after_us: int
    local_date: str
    utc_offset_seconds: int


@dataclass(frozen=True)
class OriginalCapture:
    stdout: bytes
    stderr: bytes
    original_pid: int
    argv: tuple
    raw_wait: tuple
    returncode: int
    wait_ns: int
    stdout_eof_ns: int
    stderr_eof_ns: int
    chain: tuple
    tracer_sha256: str
    loss: str | None
    journal_failed: bool


@dataclass(frozen=True)
class HeldInputs:
    pinned: dict
    pre_capture: dict
    post_capture: dict
    ready_ns: int
    collector_start_ns: int
    guard_close_start_ns: int
    close_completion_ns: int
    clock_before: ClockPoint
    clock_after: ClockPoint
    supervisor_pid: int
    tracer_sha256: str


@dataclass(frozen=True)
class RowProof:
    index: int
    raw_row: bytes
    stdout: bytes
    stderr: bytes
    stdout_sha256: str
    rows: tuple
    monotonic_range_us: tuple
    checkpoints: checkpoint.PairEvidence


def require(value, reason):
    if not value:
        raise CustodyError('held trace: '+reason)


def integer(value, minimum=0):
    require(type(value) is int and minimum <= value <= 2**63-1, 'integer')
    return value


def clocks(before, after):
    for point in (before, after):
        require(type(point) is ClockPoint, 'clock type')
        lo, hi = integer(point.monotonic_before_us, 1), integer(point.monotonic_after_us, 1)
        require(lo <= hi <= lo+DRIFT_US, 'clock bracket')
        integer(point.wall_us, 1)
        require(type(point.local_date) is str and date.fromisoformat(point.local_date).isoformat()
                == point.local_date, 'local date')
        require(type(point.utc_offset_seconds) is int
                and -86400 < point.utc_offset_seconds < 86400, 'UTC offset')
        local = datetime(1970, 1, 1, tzinfo=timezone.utc)+timedelta(
            microseconds=point.wall_us+point.utc_offset_seconds*1_000_000)
        require(local.date().isoformat() == point.local_date, 'epoch local date')
    require(before.local_date == after.local_date
            and before.utc_offset_seconds == after.utc_offset_seconds, 'date or offset changed')
    require(before.monotonic_after_us < after.monotonic_before_us
            and before.wall_us < after.wall_us, 'clock order or wrap')
    # The possible offset intervals must agree within the existing drift allowance.
    offsets = [(p.monotonic_before_us-p.wall_us, p.monotonic_after_us-p.wall_us)
               for p in (before, after)]
    require(max(x[0] for x in offsets) <= min(x[1] for x in offsets)+DRIFT_US,
            'wall monotonic drift')


def row_range(timestamp, before, after):
    clocks_us = tuple((p.wall_us+p.utc_offset_seconds*1_000_000) % DAY_US
                      for p in (before, after))
    require(clocks_us[0] <= timestamp <= clocks_us[1], 'row outside clock bookends')
    lows, highs = [], []
    for point, local_us in zip((before, after), clocks_us):
        delta = timestamp-local_us
        lows.append(point.monotonic_before_us+delta-DRIFT_US)
        highs.append(point.monotonic_after_us+delta+DRIFT_US)
    lo, hi = max(lows), min(highs)
    require(lo <= hi, 'row clock disagreement')
    return lo, hi


def original(capture, inputs):
    require(type(capture) is OriginalCapture and type(inputs) is HeldInputs, 'input type')
    writer = inputs.pinned['roles']['writer']
    require(type(capture.stdout) is bytes and type(capture.stderr) is bytes
            and not capture.stderr, 'raw capture or diagnostics')
    require(capture.loss is None and capture.journal_failed is False,
            'capture loss or journal failure')
    pid = integer(capture.original_pid, 1)
    require(type(capture.argv) is tuple and capture.argv == (*PREFIX, str(writer['pid'])),
            'unfiltered selector argv')
    require(type(capture.raw_wait) is tuple and capture.raw_wait == (pid, 0)
            and all(type(x) is int for x in capture.raw_wait)
            and type(capture.returncode) is int and capture.returncode == 0, 'original wait')
    for value in (capture.wait_ns, capture.stdout_eof_ns, capture.stderr_eof_ns):
        require(inputs.collector_start_ns <= integer(value, 1)
                < inputs.ready_ns+60_000_000_000, 'original settlement time')
    require(type(capture.chain) is tuple and capture.chain, 'original chain')
    rows = list(capture.chain)
    root = next((r for r in rows if r.get('pid') == pid), None)
    require(root is not None and root.get('path') == '/usr/bin/sudo'
            and root.get('ppid') == integer(inputs.supervisor_pid, 1), 'root supervisor edge')
    require(tracer_chain(rows, pid, writer['boot']) is not None, 'rooted tracer chain')
    digest = inputs.tracer_sha256
    require(type(digest) is str and len(digest) == 64
            and all(c in '0123456789abcdef' for c in digest)
            and capture.tracer_sha256 == digest, 'tracer executable pin')


def selection(capture, inputs, pair):
    framer = Framer()
    framer.feed(capture.stdout)
    framer.finish()
    require(framer.failed is None and framer.eof, 'whole bounded capture')
    path = inputs.pinned['state_root']+'/store.identity'
    stdout_fd = inputs.pre_capture['stdout_descriptor']['fd']
    selected = None
    for index, text in enumerate(framer.rows):
        try:
            row = decode_row(text, index)
        except ValueError as exc:
            raise CustodyError('held trace: unframed row or diagnostic') from exc
        if selected is not None:
            continue
        # A parsed non-opening operation cannot be the candidate, even when
        # its operand grammar is intentionally outside the decoder's profile.
        opening = (row['op'].startswith('open')
                   or row['op'].startswith('guarded_open'))
        if not opening:
            continue
        require(not row['malformed'], 'earlier unresolved opening format')
        if row['fd'] == stdout_fd:
            continue
        if row['path'] != path:
            # fs_usage can print only a pathname tail. A proper suffix cannot
            # establish that this earlier opening addressed a different file.
            require(not (row['path'] and path.endswith(row['path'])),
                    'earlier incomplete opening path')
            continue
        require(row['op'] == 'open', 'unapproved open form')
        bounds = row_range(row['timestamp_us'], inputs.clock_before, inputs.clock_after)
        low_ns, high_ns = bounds[0]*1000, bounds[1]*1000
        lower = max(inputs.ready_ns, pair.pre.end_ns,
                    inputs.collector_start_ns)
        upper = min(capture.stdout_eof_ns, pair.post.start_ns,
                    inputs.guard_close_start_ns)
        if high_ns <= lower or low_ns >= upper:
            continue
        require(lower < low_ns <= high_ns < upper, 'candidate timing uncertainty')
        selected = index, bounds
    require(selected is not None, 'no eligible open')
    index, bounds = selected
    return RowProof(index, framer.rows[index].encode('ascii')+b'\n', capture.stdout,
                    capture.stderr, hashlib.sha256(capture.stdout).hexdigest(),
                    tuple(framer.rows), bounds, pair)


def adopt(capture: OriginalCapture, inputs: HeldInputs) -> RowProof:
    """Recompute the first eligible row; supplied booleans cannot admit it."""
    try:
        original(capture, inputs)
        pre = checkpoint.observe(inputs.pinned, inputs.pre_capture)
        post = checkpoint.observe(inputs.pinned, inputs.post_capture)
        eof = max(capture.stdout_eof_ns, capture.stderr_eof_ns)
        pair = checkpoint.pair(inputs.ready_ns, inputs.collector_start_ns, eof,
                               inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)
        clocks(inputs.clock_before, inputs.clock_after)
        require(inputs.clock_before.monotonic_after_us*1000 <= inputs.collector_start_ns
                and inputs.clock_after.monotonic_before_us*1000 >= eof,
                'clock capture enclosure')
        return selection(capture, inputs, pair)
    except (KeyError, TypeError, ValueError, AttributeError, OverflowError) as exc:
        raise CustodyError('invalid held trace inputs') from exc
