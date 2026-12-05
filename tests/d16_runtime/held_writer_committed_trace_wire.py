"""Pure settled trace wire mapping; no collector replay or lane authority."""
import json

from .held_writer_trace_row import ClockPoint, clocks
from .policy import CustodyError

CAP = 16 * 1024 * 1024
CLOSE_BOUND_NS = 70_000_000_000
SCHEMA = 'd16-held-observation-evidence-v1'
_CLOCK = ('monotonic_before_us', 'wall_us', 'monotonic_after_us',
          'local_date', 'utc_offset_seconds')


def require(value, reason):
    if not value:
        raise CustodyError('trace_observation:' + reason)


def _keys(value, keys):
    require(type(value) is dict and set(value) == set(keys.split()), 'exact_keys')


def _integer(value):
    require(type(value) is int and 0 <= value <= 2**63-1, 'integer')
    return value


def _canonical(value):
    raw = json.dumps(value, sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True, allow_nan=False).encode('ascii')
    require(0 < len(raw) <= CAP, 'file_cap')
    return raw


def _pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, 'duplicate_key')
        result[key] = value
    return result


def _load(raw):
    require(type(raw) is bytes, 'input_type')
    require(len(raw) > 0, 'empty_input')
    require(len(raw) <= CAP, 'file_cap')
    try:
        value = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
            parse_constant=lambda _: (_ for _ in ()).throw(CustodyError('trace_observation:constant')))
        require(_canonical(value) == raw, 'canonical')
        return value
    except (ValueError, TypeError, UnicodeError, RecursionError) as exc:
        raise CustodyError('trace_observation:encoding') from exc


def _clock(point, writing):
    if writing:
        require(type(point) is ClockPoint, 'clock_type')
        return {name: getattr(point, name) for name in _CLOCK}
    _keys(point, ' '.join(_CLOCK))
    return ClockPoint(**point)


def _fields(value):
    _keys(value, 'schema collector_witness clock_before clock_after sample_sha256 ready_ns '
          'collector_start_ns close_started_ns close_completed_ns close_reason close_error close_error_ns')
    require(value['schema'] == SCHEMA, 'schema')
    before, after = (_clock(value[name], False) for name in ('clock_before', 'clock_after'))
    try:
        clocks(before, after)
    except (TypeError, ValueError, OverflowError) as exc:
        raise CustodyError('trace_observation:clock_shape') from exc
    samples = value['sample_sha256']
    require(type(samples) is list and len(samples) == 2 and all(type(v) is str
        and len(v) == 64 and all(c in '0123456789abcdef' for c in v) for v in samples), 'sample_digests')
    ready, start, lo, hi = (_integer(value[name]) for name in
        ('ready_ns', 'collector_start_ns', 'close_started_ns', 'close_completed_ns'))
    require(0 < ready <= start < lo <= hi <= ready+CLOSE_BOUND_NS, 'chronology')
    require(value['close_reason'] == 'requested' and value['close_error'] is None
            and value['close_error_ns'] is None, 'healthy_requested_close')
    nested = value['collector_witness']
    _keys(nested, 'schema variant structural witnesses')
    require(nested['schema'] == 'd16-held-collector-evidence-v1'
            and nested['variant'] == 'captured-custody', 'nested_schema')
    return before, after


def encode(*, collector_witness, clock_before, clock_after, sample_sha256,
           ready_ns, collector_start_ns, close_started_ns, close_completed_ns,
           close_reason='requested', close_error=None, close_error_ns=None):
    require(type(sample_sha256) is tuple, 'sample_tuple')
    value = dict(schema=SCHEMA, collector_witness=_load(collector_witness),
        clock_before=_clock(clock_before, True), clock_after=_clock(clock_after, True),
        sample_sha256=list(sample_sha256), ready_ns=ready_ns, collector_start_ns=collector_start_ns,
        close_started_ns=close_started_ns, close_completed_ns=close_completed_ns,
        close_reason=close_reason, close_error=close_error, close_error_ns=close_error_ns)
    _fields(value)
    return _canonical(value)
