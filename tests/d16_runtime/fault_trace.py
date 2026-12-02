"""Pure, bounded scoring of an externally corroborated write-trace projection.

Producer attestations are prerequisites, not facts established by this module.
No process label or observed B= field supplies identity or requested length.
"""

import re


_MAX_INT = (1 << 63) - 1
_DAY_US = 86_400_000_000
_FLAGS = (
    'integrity_verified', 'clock_verified', 'fd_lifetime_verified',
    'nonempty_workload_verified', 'nonwrite_target_error',
)
_KEYS = set(_FLAGS) | {
    'argv', 'write_stdout', 'stderr', 'exit_code', 'readiness_us',
    'start_us', 'end_us', 'registered', 'before', 'after',
}
_IDENTITY_KEYS = {
    'pid', 'uid', 'boot', 'start_seconds', 'start_microseconds',
    'executable', 'fd', 'writable', 'path', 'device', 'inode',
}
_ARGV = ['/usr/bin/sudo', '-n', '/usr/bin/fs_usage', '-w', '-f', 'filesys', '-t', '5']
_ROW = re.compile(
    r'([0-9]{2}):([0-9]{2}):([0-9]{2})\.([0-9]{6})[ \t]+'
    r'(write|write_nocancel)[ \t]+F=([0-9]+)'
    r'(?:[ \t]+B=0x([0-9a-fA-F]+)|[ \t]*\[[ \t]*([0-9]+)[ \t]*\])[ \t]+'
    r'[0-9]+\.[0-9]+[ \t]+[A-Za-z0-9_-]+\.[0-9]+'
)


def _integer(value, minimum=0, maximum=_MAX_INT):
    return type(value) is int and minimum <= value <= maximum


def _path(value):
    return (type(value) is str and len(value) <= 1024 and value.startswith('/')
            and len(value.encode('utf-8', errors='surrogatepass')) <= 1024
            and '\x00' not in value and not any(0xD800 <= ord(c) <= 0xDFFF for c in value)
            and all(part not in ('', '.', '..') for part in value.split('/')[1:]))


def _identity(value):
    if (type(value) is not dict or len(value) != len(_IDENTITY_KEYS)
            or set(value) != _IDENTITY_KEYS):
        return False
    if not all(_integer(value[k], 1) for k in ('pid', 'device', 'inode', 'fd', 'start_seconds')):
        return False
    return (_integer(value['uid']) and value['uid'] == 503
            and _integer(value['start_microseconds'], 0, 999_999)
            and type(value['boot']) is str
            and re.fullmatch(r'[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', value['boot']) is not None
            and value['writable'] is True and _path(value['executable'])
            and _path(value['path']) and value['path'].endswith('/stdout.raw'))


def _input_shape(document):
    if (type(document) is not dict or len(document) != len(_KEYS)
            or set(document) != _KEYS):
        return False
    return (type(document['argv']) is list and len(document['argv']) == 9
            and all(type(arg) is str and len(arg) <= 64 for arg in document['argv'])
            and type(document['write_stdout']) is bytes and len(document['write_stdout']) <= 65_536
            and type(document['stderr']) is bytes and len(document['stderr']) <= 4096
            and _integer(document['exit_code'], -(1 << 63))
            and all(type(document[k]) is bool for k in _FLAGS)
            and all(_integer(document[k], -(1 << 63)) for k in ('readiness_us', 'start_us', 'end_us')))


def _result(verdict, reason, rows=None, match=None):
    return {
        'verdict': verdict, 'reason': reason,
        'matched_index': None if match is None else match['index'],
        'matched_line': None if match is None else match['line'],
        'errno': None if match is None else match['errno'],
        'target_rows': [] if rows is None else rows,
    }


def _prerequisite(document):
    if not _input_shape(document):
        return 'invalid_input'
    if document['exit_code'] != 0 or document['stderr']:
        return 'trace_error'
    identities = [document[k] for k in ('registered', 'before', 'after')]
    if (not all(_identity(item) for item in identities)
            or not identities[0] == identities[1] == identities[2]):
        return 'identity'
    if document['argv'] != _ARGV + [str(identities[0]['pid'])]:
        return 'identity'
    if not all(document[k] for k in ('integrity_verified', 'fd_lifetime_verified', 'nonempty_workload_verified')):
        return 'integrity'
    ready, start, end = (document[k] for k in ('readiness_us', 'start_us', 'end_us'))
    if not document['clock_verified'] or not 0 < ready < start < end < _DAY_US or end - ready > 5_000_000:
        return 'clock_or_readiness'
    if document['nonwrite_target_error']:
        return 'nonwrite_target_error'
    return None


def _parse_line(line, index):
    match = _ROW.fullmatch(line)
    if match is None:
        return None
    hour, minute, second, microsecond = map(int, match.group(1, 2, 3, 4))
    fd = int(match[6])
    observed = None if match[7] is None else int(match[7], 16)
    errno = None if match[8] is None else int(match[8])
    if (hour > 23 or minute > 59 or second > 59 or fd > _MAX_INT
            or (observed is not None and observed > _MAX_INT)
            or (errno is not None and not 0 < errno <= _MAX_INT)):
        return None
    return {
        'index': index,
        'timestamp_us': ((hour * 60 + minute) * 60 + second) * 1_000_000 + microsecond,
        'syscall': match[5], 'fd': fd, 'observed_b': observed, 'errno': errno, 'line': line,
    }


def _parse(raw):
    if raw and not raw.endswith(b'\n'):
        return None
    lines = raw.split(b'\n')[:-1] if raw else []
    if len(lines) > 128 or any(len(line) + 1 > 512 for line in lines):
        return None
    try:
        rows = [_parse_line(line.decode('ascii'), index) for index, line in enumerate(lines)]
    except UnicodeDecodeError:
        return None
    return None if any(row is None for row in rows) else rows


def _score(document, rows):
    target = [row for row in rows if row['fd'] == document['registered']['fd']]
    start, end = document['start_us'], document['end_us']
    if any(row['timestamp_us'] in (start, end) for row in target):
        return _result('refused', 'gate_boundary')
    if any(row['timestamp_us'] > end for row in target):
        return _result('refused', 'target_after_window')
    target = [row for row in target if start < row['timestamp_us'] < end]
    if any(row['errno'] not in (None, 28) for row in target):
        return _result('refused', 'target_other_errno')
    faults = [index for index, row in enumerate(target) if row['errno'] == 28]
    if faults and faults[0] != len(target) - 1:
        return _result('refused', 'target_after_enospc')
    if faults:
        return _result('pass', 'target_write_enospc', target, target[-1])
    return _result('unexercised', 'target_success_only' if target else 'no_target_write', target)


def evaluate(document):
    """Return closed evidence; refusal reasons follow the approved priority order."""
    reason = _prerequisite(document)
    if reason is not None:
        return _result('refused', reason)
    rows = _parse(document['write_stdout'])
    if rows is None:
        return _result('refused', 'invalid_trace')
    if any(left['timestamp_us'] >= right['timestamp_us'] for left, right in zip(rows, rows[1:])):
        return _result('refused', 'row_order')
    return _score(document, rows)
