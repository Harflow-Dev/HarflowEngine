"""Pure structural decoder for recorded, externally authenticated observations."""

import hashlib
import re

_I32 = (1 << 31) - 1
_I64 = (1 << 63) - 1
_UUID = r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}'
_ID_KEYS = {'pid', 'start_seconds', 'start_microseconds', 'boot', 'ppid',
            'pgid', 'session', 'executable'}
_PIN_KEYS = {'case_id', 'observer_sha256', 'sealed_registration_sha256',
             'role', 'identity'}
_PROBE_KEYS = {'start_ns', 'end_ns', 'argv', 'stdout', 'stderr', 'exit_status',
               'stdout_eof', 'stderr_eof'}


def _fail(reason):
    raise ValueError(reason)


def _shape(value, keys, reason):
    if (type(value) is not dict or len(value) != len(keys)
            or any(type(key) is not str for key in value) or value.keys() != keys):
        _fail(reason)


def _integer(value, minimum, maximum, reason):
    if type(value) is not int or not minimum <= value <= maximum:
        _fail(reason)
    return value


def _text(value, pattern, maximum, reason):
    if (type(value) is not str or len(value) > maximum
            or re.fullmatch(pattern, value, flags=re.ASCII) is None):
        _fail(reason)
    return value


def _path(value, reason):
    if (type(value) is not str or not 1 < len(value) <= 1024
            or not value.startswith('/')
            or any(not 32 <= ord(char) <= 126 for char in value)
            or any(part in ('', '.', '..') for part in value[1:].split('/'))):
        _fail(reason)
    return value


def _identity(value, reason):
    _shape(value, _ID_KEYS, reason)
    _integer(value['pid'], 2, _I32, reason)
    _integer(value['start_seconds'], 1, _I64, reason)
    _integer(value['start_microseconds'], 0, 999999, reason)
    _integer(value['ppid'], 0, _I32, reason)
    for key in ('pgid', 'session'):
        _integer(value[key], 1, _I32, reason)
    _text(value['boot'], _UUID, 36, reason)
    _path(value['executable'], reason)


def _pins(pinned, bracket):
    _shape(pinned, _PIN_KEYS, 'pin')
    _text(pinned['case_id'], r'[A-Za-z0-9][A-Za-z0-9_.:-]*', 128, 'pin')
    for key in ('observer_sha256', 'sealed_registration_sha256'):
        _text(pinned[key], r'[0-9a-f]{64}', 64, 'pin')
    if type(pinned['role']) is not str or pinned['role'] not in ('owner', 'writer', 'fake'):
        _fail('pin')
    _identity(pinned['identity'], 'pin')
    _shape(bracket, {'case_id', 'observer_sha256', 'sealed_registration_sha256',
                     'before', 'exchange', 'after'}, 'source')
    for key in ('case_id', 'observer_sha256', 'sealed_registration_sha256'):
        if type(bracket[key]) is not str or bracket[key] != pinned[key]:
            _fail('source')


def _probe(probe, boot):
    _shape(probe, _PROBE_KEYS, 'boot')
    argv = probe['argv']
    if (type(argv) is not list or len(argv) != 3
            or any(type(arg) is not str for arg in argv)
            or argv != ['/usr/sbin/sysctl', '-n', 'kern.bootsessionuuid']):
        _fail('boot')
    if (type(probe['exit_status']) is not int or probe['exit_status'] != 0
            or probe['stdout_eof'] is not True or probe['stderr_eof'] is not True
            or type(probe['stderr']) is not bytes or probe['stderr'] != b''):
        _fail('boot')
    raw = probe['stdout']
    if type(raw) is not bytes or len(raw) != 37:
        _fail('boot')
    try:
        text = raw.decode('ascii')
    except UnicodeDecodeError:
        _fail('boot')
    uuid = text[:-1]
    if (text[-1:] != '\n' or uuid not in (uuid.lower(), uuid.upper())
            or re.fullmatch(_UUID, uuid.lower()) is None or uuid.lower() != boot):
        _fail('boot')


def _positions(bracket):
    positions = []
    for key in ('before', 'exchange', 'after'):
        item = bracket[key]
        for field in ('start_ns', 'end_ns'):
            positions.append(_integer(item[field], 1, _I64, 'order'))
    if any(left >= right for left, right in zip(positions, positions[1:])):
        _fail('order')
    return positions[0], positions[-1]


def _decimal(token, minimum, maximum):
    _text(token, r'0|[1-9][0-9]*', 19, 'wire')
    return _integer(int(token), minimum, maximum, 'wire')


def _sample(tokens, original):
    if len(tokens) != 11 or tokens[:2] != ['D16/1', 'sample']:
        _fail('wire')
    observed = dict(zip(('pid', 'start_seconds', 'start_microseconds', 'boot',
                         'ppid', 'pgid', 'session'), tokens[2:9]))
    for key, low, high in (('pid', 2, _I32), ('start_seconds', 1, _I64),
                           ('start_microseconds', 0, 999999), ('ppid', 0, _I32),
                           ('pgid', 1, _I32), ('session', 1, _I32)):
        observed[key] = _decimal(observed[key], low, high)
    _text(observed['boot'], _UUID, 36, 'wire')
    if tokens[9] not in ('0', '1'):
        _fail('wire')
    encoded = _text(tokens[10], r'(?:[0-9a-f]{2})+', 2048, 'wire')
    try:
        observed['executable'] = bytes.fromhex(encoded).decode('ascii')
    except (ValueError, UnicodeDecodeError):
        _fail('wire')
    _path(observed['executable'], 'wire')
    if observed != original:
        _fail('identity')
    return 'matching_exited' if tokens[9] == '1' else 'matching_live', None


def _reply(frame, sample, original):
    if type(frame) is not bytes or not 1 <= len(frame) <= 8192:
        _fail('wire')
    if (frame[-1:] != b'\n' or any(not 32 <= char <= 126 for char in frame[:-1])
            or frame.startswith(b' ') or frame.endswith(b' \n') or b'  ' in frame):
        _fail('wire')
    tokens = frame[:-1].decode('ascii').split(' ')
    if tokens == ['D16/1', 'refused']:
        return 'refused', None
    if len(tokens) == 4 and tokens[:3] == ['D16/1', 'refused', 'pending-helper']:
        return 'pending_helper', _decimal(tokens[3], 2, _I32)
    if sample:
        return _sample(tokens, original)
    statuses = {'Dead': 'observed_absent', 'Mismatch': 'mismatch', 'Unknown': 'unknown',
                'Exited': 'reported_exited', 'Matching': 'reported_matching'}
    if len(tokens) != 3 or tokens[:2] != ['D16/1', 'observation'] or tokens[2] not in statuses:
        _fail('wire')
    return statuses[tokens[2]], None


def decode_observation(pinned, bracket):
    """Decode supplied captures without authenticating their provenance or acting."""
    _pins(pinned, bracket)
    _shape(bracket['before'], _PROBE_KEYS, 'boot')
    _shape(bracket['after'], _PROBE_KEYS, 'boot')
    exchange = bracket['exchange']
    _shape(exchange, {'start_ns', 'end_ns', 'request', 'reply'}, 'wire')
    start, end = _positions(bracket)
    identity = pinned['identity']
    _probe(bracket['before'], identity['boot'])
    _probe(bracket['after'], identity['boot'])
    request = exchange['request']
    sample_request = f"sample {identity['pid']}\n".encode('ascii')
    observe_request = f"observe {pinned['role']}\n".encode('ascii')
    if type(request) is not bytes or request not in (sample_request, observe_request):
        _fail('wire')
    status, pending = _reply(exchange['reply'], request == sample_request, identity)
    return {'case_id': pinned['case_id'], 'role': pinned['role'], 'pid': identity['pid'],
            'observer_sha256': pinned['observer_sha256'],
            'sealed_registration_sha256': pinned['sealed_registration_sha256'],
            'boot': identity['boot'], 'start_ns': start, 'end_ns': end,
            'request_sha256': hashlib.sha256(request).hexdigest(),
            'reply_sha256': hashlib.sha256(exchange['reply']).hexdigest(),
            'status': status, 'pending_helper_pid': pending, 'release_wait': 'unknown'}
