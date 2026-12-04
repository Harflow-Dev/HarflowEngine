"""Pure comparison of supplied held-writer captures; no capture provenance inferred."""
from dataclasses import dataclass
from decimal import Decimal, InvalidOperation, ROUND_FLOOR
import hashlib
import math
from pathlib import PurePosixPath
import re
import uuid

from .policy import CustodyError, Identity
from .protocol import finite_json


@dataclass(frozen=True)
class Projection:
    start_ns: int
    end_ns: int
    lifecycle_revision: int
    stable: tuple
    init_bytes: bytes


@dataclass(frozen=True)
class PairEvidence:
    pre: Projection
    post: Projection
    timestamps: tuple


def _require(value, message):
    if not value:
        raise CustodyError(message)


def _integer(value, low=0, high=2**63-1):
    _require(type(value) is int and low <= value <= high, 'integer bound/type')
    return value


def _path(value):
    _require(type(value) is str and 0 < len(value) <= 4096, 'canonical path')
    _require(not value.startswith('//') and all(c.isprintable() for c in value), 'canonical path')
    path = PurePosixPath(value)
    _require(path.is_absolute() and str(path) == value and '..' not in path.parts,
             'canonical path')
    return value


def _identity_pair(value):
    _require(type(value) in (list, tuple) and len(value) == 2, 'file identity')
    return tuple(_integer(x) for x in value)


def _role(value):
    keys = ('uid', 'pid', 'ppid', 'pgid', 'session', 'executable', 'boot',
            'start_seconds', 'start_microseconds')
    _require(type(value) is dict and set(value) == set(keys), 'role shape')
    for key in ('uid', 'pid', 'ppid', 'pgid', 'session', 'start_seconds', 'start_microseconds'):
        _integer(value[key], high=2**31-1 if key in ('pid', 'ppid', 'pgid', 'session') else 2**63-1)
    _path(value['executable'])
    identity = Identity(value['pid'], value['start_seconds'], value['start_microseconds'], value['boot'])
    _require(value['boot'] == identity.boot_uuid, 'canonical role boot')
    return tuple(value[k] for k in keys), identity


def _bookend(before, after, path, kind):
    _require(type(before) is dict and type(after) is dict, 'layout record')
    keys = {'path', 'device', 'inode', 'kind'}
    _require(set(before) == keys and set(after) == keys, 'layout shape')
    for row in (before, after):
        _require(_path(row['path']) == path and row['kind'] == kind, 'layout path/kind')
        _integer(row['device']); _integer(row['inode'])
    _require(before == after, 'layout changed')
    return (path, before['device'], before['inode'], kind)


def _raw(value, baseline, expected_length):
    _require(type(value) is dict and type(baseline) is dict, 'raw shape')
    keys = {'device', 'inode', 'length', 'sha256'}
    _require(set(value) == keys | {'data'} and set(baseline) == keys, 'raw record shape')
    data = value['data']
    _require(type(data) is bytes and len(data) == expected_length, 'raw byte length')
    identity = (_integer(value['device']), _integer(value['inode']))
    digest = hashlib.sha256(data).hexdigest()
    _require(_integer(value['length']) == len(data) and value['sha256'] == digest, 'raw digest/size')
    _require(identity == (_integer(baseline['device']), _integer(baseline['inode']))
             and _integer(baseline['length']) == len(data) and baseline['sha256'] == digest,
             'ready raw differs')
    return identity + (len(data), digest, data)


def observe(pinned, capture):
    """Validate one independent supplied capture against authenticated ready values."""
    try:
        return _observe(pinned, capture)
    except (KeyError, TypeError, ValueError, AttributeError, InvalidOperation, OverflowError) as exc:
        raise CustodyError('invalid held checkpoint capture') from exc


def _observe(pinned, capture):
    _require(type(pinned) is dict and type(capture) is dict, 'capture shape')
    _require(set(pinned) == {'roles','binding','init_length','baseline','base','state_root'}, 'pinned shape')
    _require(set(capture) == {'start_ns','end_ns','writer_before','writer_after','root_before',
                            'root_after','marker_before','marker_after','stdout_descriptor','checkpoint'},
             'capture keys')
    start, end = (_integer(capture[k], 1) for k in ('start_ns', 'end_ns'))
    _require(start < end, 'sample order')
    base = _path(pinned['base']); root = _path(pinned['state_root'])
    _require(root == base + '/state', 'state root')
    binding = pinned['binding']
    _require(type(binding) is dict and set(binding) == {'generation','task','attempt','operation','oracle','shared_memory_rebuild_possible'}, 'binding shape')
    _require(binding['oracle'] == 'scratch-query-only-schema9'
             and binding['shared_memory_rebuild_possible'] is True, 'binding oracle')
    for key in ('generation','task','attempt','operation'):
        value = binding[key]
        _require(type(value) is str and re.fullmatch('[A-Za-z0-9_-]{1,64}', value), 'binding token')
        if key != 'task':
            _require(re.fullmatch('[0-9a-f]{32}', value), 'binding token')
    roles = pinned['roles']
    _require(type(roles) is dict and set(roles) == {'writer','owner','fake'}, 'roles shape')
    role_keys = []
    identities = {}
    for name in ('writer', 'owner', 'fake'):
        key, ident = _role(roles[name]); role_keys.append((name, key)); identities[name] = ident
    _require(all(roles[name]['uid'] == 503 for name in roles), 'role UID')
    _require(len({ident.pid for ident in identities.values()}) == 3, 'distinct role PIDs')
    _require(all(roles[name][key] > 0 for name in roles for key in ('ppid','pgid','session')), 'positive topology')
    owner_pid = roles['owner']['pid']
    _require(roles['writer']['executable'] == roles['owner']['executable'], 'release executable differs')
    _require(roles['owner']['pgid'] == owner_pid and roles['owner']['session'] == owner_pid
             and all(roles[name]['ppid'] == owner_pid
                     and roles[name]['pgid'] == owner_pid
                     and roles[name]['session'] == owner_pid for name in ('fake','writer')),
             'sealed role topology')
    _require(len({ident.boot_uuid for ident in identities.values()}) == 1, 'role boot mismatch')
    for name in ('writer_before', 'writer_after'):
        sample = capture[name]
        _require(type(sample) is dict and sample.get('zombie') is False, 'writer state')
        actual = dict(sample); del actual['zombie']
        _require(_role(actual)[0] == role_keys[0][1], 'writer identity differs')
    layout = _bookend(capture['root_before'], capture['root_after'], root, 'directory')
    marker = _bookend(capture['marker_before'], capture['marker_after'], root+'/store.identity', 'regular')
    cp, baseline = capture['checkpoint'], pinned['baseline']
    _require(type(cp) is dict and type(baseline) is dict, 'checkpoint shape')
    _require(cp['binding'] == binding, 'checkpoint binding')
    for name in ('owner', 'fake'):
        _require(type(cp[name]) is Identity and cp[name] == identities[name], 'checkpoint role')
    database = _identity_pair(cp['database_identity'])
    _require(database == _identity_pair(baseline['database_identity']), 'database changed')
    revision = _integer(cp['lifecycle_revision'])
    _require(revision >= _integer(baseline['lifecycle_revision']), 'revision regressed')
    ownership = (_integer(cp['ownership_phase']), _integer(cp['ownership_revision']))
    _require(ownership[0] in (2, 3) and ownership ==
             (_integer(baseline['ownership_phase']), _integer(baseline['ownership_revision'])), 'ownership changed')
    length = _integer(pinned['init_length'], 1, 16383)
    for row in (cp, baseline):
        _require(_integer(row['stdout_offset']) == length and _integer(row['stderr_offset']) == 0, 'offset differs')
    stdout = _raw(cp['stdout'], baseline['stdout'], length)
    stderr = _raw(cp['stderr'], baseline['stderr'], 0)
    data = stdout[-1]
    _require(data.endswith(b'\n') and data.count(b'\n') == 1, 'init frame boundary')
    frame = finite_json(data[:-1], cap=16384)
    _require(set(frame) == {'type','subtype','session_id','tools'} and frame['type'] == 'system'
             and frame['subtype'] == 'init' and frame['tools'] == [{'name':'Read'}], 'init semantics')
    session = frame['session_id']
    _require(type(session) is str and str(uuid.UUID(session)) == session, 'session UUID')
    _require(len({layout[1],marker[1],database[0],stdout[0],stderr[0]}) == 1, 'layout device')
    fd = capture['stdout_descriptor']
    _require(type(fd) is dict and set(fd) == {'path','device','inode','fd','access'}, 'descriptor shape')
    expected = root+'/private-payload/'+binding['generation']+'/'+binding['task']+'/'+binding['attempt']+'/stdout.raw'
    _require(_path(fd['path']) == expected and (_integer(fd['device']),_integer(fd['inode'])) == stdout[:2], 'descriptor identity')
    number = _integer(fd['fd'], 0, 2**31-1)
    _require(type(fd['access']) is str and fd['access'] in ('u','w'), 'descriptor access')
    observed = cp['observed_at']
    _require(type(observed) in (float,int) and math.isfinite(observed), 'observation clock')
    observed_ns = int((Decimal(repr(observed))*10**9).to_integral_value(rounding=ROUND_FLOOR))
    _require(start <= observed_ns <= end, 'observation outside envelope')
    stable = (tuple(role_keys), tuple(sorted(binding.items())), base,root,database,ownership,
              layout,marker,stdout,stderr,number,fd['access'],expected,length)
    return Projection(start,end,revision,stable,data)


def pair(ready_ns, collector_start_ns, collector_last_eof_ns,
         guard_input_close_start_ns, close_completion_ns, pre, post):
    """Compare captured ordering only; caller independently proves custody and EOF."""
    times = tuple(_integer(x,1) for x in (ready_ns,collector_start_ns,collector_last_eof_ns,
                                         guard_input_close_start_ns,close_completion_ns))
    _require(type(pre) is Projection and type(post) is Projection, 'projection type')
    for projection in (pre, post):
        _integer(projection.start_ns, 1); _integer(projection.end_ns, 1)
        _integer(projection.lifecycle_revision)
    ready, collector, eof, close_start, close_end = times
    _require(ready <= pre.start_ns < pre.end_ns < collector <= ready+30*10**9
             and collector < eof < post.start_ns < post.end_ns <= ready+60*10**9
             and post.end_ns < close_start <= close_end <= ready+70*10**9, 'held checkpoint timing')
    _require(pre.stable == post.stable and pre.init_bytes == post.init_bytes
             and post.lifecycle_revision >= pre.lifecycle_revision, 'held checkpoint changed')
    return PairEvidence(pre,post,times)
