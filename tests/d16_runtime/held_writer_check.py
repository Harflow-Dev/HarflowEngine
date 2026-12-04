"""Pure integrity checks for inert held-writer packets."""
import hashlib
import json
import re

_PACKET_CAP = 65536
_TOOL_CAP = 128 * 1024 * 1024
_SOURCE_CAP = 1024 * 1024
_TOTAL_CAP = 256 * 1024 * 1024

_HEX = re.compile(r"[0-9a-f]+\Z")
_ROLES = {'ctl', 'observer', 'python', 'fake_python', 'sudo', 'fs_usage', 'ps', 'lsof', 'sysctl'}
_FIXED = {'sudo': '/usr/bin/sudo', 'fs_usage': '/usr/bin/fs_usage', 'ps': '/bin/ps', 'lsof': '/usr/sbin/lsof', 'sysctl': '/usr/sbin/sysctl'}
_SCOPE = {'layout': 'ordinary-private', 'mode': 'output-control', 'output_gate': 'held', 'result_gate': 'held', 'stop': 'guardian-input-eof'}
_BUDGETS = {'collector_start': 30, 'held_evidence': 60, 'cooperative_eof': 70, 'guardian_input': 90, 'guardian_lifetime': 300, 'outer_lifetime': 305, 'trace': 5}


def _fail(reason):
    raise ValueError(reason)


def _keys(value, keys, reason):
    if type(value) is not dict or len(value) != len(keys) or any(type(k) is not str for k in value) or set(value) != set(keys):
        _fail(reason)


def _hex(value, length):
    return type(value) is str and len(value) == length and _HEX.fullmatch(value) is not None


def _path(value):
    if type(value) is not str or not 1 < len(value) <= 1024 or not value.isascii():
        return False
    return value.startswith('/') and all(32 <= ord(c) < 127 for c in value) and all(p not in ('', '.', '..') for p in value[1:].split('/'))


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            _fail('packet')
        result[key] = value
    return result


def _integer(token):
    if len(token.lstrip('-')) > 19:
        _fail('packet')
    return int(token)


def _noninteger(_):
    _fail('packet')


def validate_check(packet_bytes, *, expected_sha256, artifacts):
    """Compare caller-supplied packet and artifact bytes without opening paths."""
    if type(packet_bytes) is not bytes or not 0 < len(packet_bytes) <= _PACKET_CAP:
        _fail('packet')
    if not _hex(expected_sha256, 64):
        _fail('digest')
    digest = hashlib.sha256(packet_bytes).hexdigest()
    if digest != expected_sha256:
        _fail('digest')
    try:
        packet = json.loads(packet_bytes.decode('ascii'), object_pairs_hook=_pairs, parse_int=_integer, parse_float=_noninteger, parse_constant=_noninteger)
    except (UnicodeError, json.JSONDecodeError, RecursionError):
        _fail('packet')
    _keys(packet, ('schema', 'selector', 'uid', 'engine_head', 'scope', 'budgets', 'tools', 'sources'), 'schema')
    if type(packet['schema']) is not str or packet['schema'] != 'd16-held-writer-check-v1' or type(packet['uid']) is not int or packet['uid'] != 503 or not _hex(packet['engine_head'], 40):
        _fail('schema')
    if type(packet['selector']) is not str or packet['selector'] != 'check':
        _fail('selector')
    _keys(packet['scope'], _SCOPE, 'scope')
    if any(type(packet['scope'][k]) is not str or packet['scope'][k] != v for k, v in _SCOPE.items()):
        _fail('scope')
    _keys(packet['budgets'], _BUDGETS, 'budgets')
    if any(type(packet['budgets'][k]) is not int or packet['budgets'][k] != v for k, v in _BUDGETS.items()):
        _fail('budgets')
    _keys(packet['tools'], _ROLES, 'pins')
    pins = {}
    limits = {}
    for role, pin in packet['tools'].items():
        _keys(pin, ('path', 'sha256'), 'pins')
        path, sha = pin['path'], pin['sha256']
        if not _path(path) or not _hex(sha, 64):
            _fail('pins')
        if role in _FIXED and path != _FIXED[role]:
            _fail('pins')
        if path in pins and pins[path] != sha:
            _fail('pins')
        pins[path], limits[path] = sha, _TOOL_CAP
    sources = packet['sources']
    if type(sources) is not list or not 1 <= len(sources) <= 128:
        _fail('pins')
    for pin in sources:
        _keys(pin, ('path', 'sha256'), 'pins')
        path, sha = pin['path'], pin['sha256']
        if not _path(path) or not _hex(sha, 64) or path in pins:
            _fail('pins')
        pins[path], limits[path] = sha, _SOURCE_CAP
    if type(artifacts) is not dict or len(artifacts) != len(pins):
        _fail('artifacts')
    total = 0
    for path, data in artifacts.items():
        if not _path(path) or type(data) is not bytes or path not in pins or not 0 < len(data) <= limits[path]:
            _fail('artifacts')
        total += len(data)
        if total > _TOTAL_CAP:
            _fail('artifacts')
    if set(artifacts) != set(pins):
        _fail('artifacts')
    for path, data in artifacts.items():
        if hashlib.sha256(data).hexdigest() != pins[path]:
            _fail('artifacts')
    return {'scope': 'held-writer-read-only-check', 'packet_sha256': digest, 'engine_head': packet['engine_head'], 'source_count': len(sources), 'artifact_count': len(pins), 'launch_authorized': False}
