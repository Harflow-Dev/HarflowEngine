"""Pure projection of authenticated guardian artifacts; no acquisition or effects."""
import base64
import hashlib
import re
from .protocol import finite_json
from .held_guardian_native_wait import terminal
from .policy import CustodyError
from .held_writer_supervisor import FinalReceipt
from .held_guardian_host_io import BOOT, NUMERIC, ENV
from .held_guardian_host import packed
from .held_guardian_host_census import numeric
from .release_observer_evidence import _identity, _probe, decode_observation


def require(ok, reason):
    if not ok:
        raise CustodyError('final evidence: ' + reason)


def _int(value, low=0, high=2**63-1):
    return type(value) is int and low <= value <= high


def _tags(value, depth=0, budget=None):
    if budget is None:
        budget = [400000]
    budget[0] -= 1
    require(depth <= 40 and budget[0] >= 0, 'tag bounds')
    if type(value) is list:
        return [_tags(x, depth+1, budget) for x in value]
    if type(value) is not dict:
        return value
    if '$bytes' in value:
        require(set(value) == {'$bytes'} and type(value['$bytes']) is str, 'bytes tag')
        try:
            raw = base64.b64decode(value['$bytes'], validate=True)
        except (ValueError, UnicodeError) as exc:
            raise CustodyError('final evidence: base64') from exc
        require(base64.b64encode(raw).decode('ascii') == value['$bytes'], 'base64 canonical')
        return raw
    if '$intmap' in value:
        require(set(value) == {'$intmap'} and type(value['$intmap']) is list
                and 0 < len(value['$intmap']) <= 8192, 'intmap')
        result, previous = {}, -1
        for pair in value['$intmap']:
            require(type(pair) is list and len(pair) == 2 and _int(pair[0], 0, 2**31-1)
                    and pair[0] > previous, 'intmap order')
            previous = pair[0]
            result[pair[0]] = _tags(pair[1], depth+1, budget)
        return result
    require(not any(key.startswith('$') for key in value), 'unsupported tag')
    return {key: _tags(item, depth+1, budget) for key, item in value.items()}


def _owned(item, *, observer=False):
    require(type(item) is dict and _int(item.get('pid'), 2, 2**31-1)
            and item.get('configured') is True
            and _int(item.get('original'), 1), 'owned provenance')
    handles = item.get('original_handles')
    require(type(handles) is dict and set(handles) == {'stdin', 'stdout', 'stderr'}
            and all(_int(x, 1) for x in handles.values()) and len(set(handles.values())) == 3,
            'original handles')
    if observer:
        return
    require(item.get('record_attempted') is True, 'owned recording')
    require(type(item.get('wait_result')) is int and -255 <= item['wait_result'] <= 255
            and item.get('stdin_closed') is True and item.get('stdout_eof') is True
            and item.get('stderr_eof') is True and _int(item.get('start_ns'), 1)
            and _int(item.get('end_ns'), item['start_ns']+1), 'owned settlement')


def _command(item, argv, code):
    _owned(item)
    require(item.get('kind') == 'metadata' and item.get('argv') == argv
            and item.get('environment') == ENV and item.get('wait_result') == code
            and item.get('failed') is False and item.get('stderr') == b''
            and type(item.get('stdout')) is bytes, 'final command')


def _decode(*, base, nonce, boot, observer_sha256, final_frame, final_bytes,
            retained_bytes, ready_bytes, require_raw_guardian_roster=False):
    require(type(require_raw_guardian_roster) is bool, 'raw roster selector')
    require(type(base) is str and 1 < len(base) <= 1024 and base.startswith('/')
            and all(p not in ('', '.', '..') for p in base[1:].split('/'))
            and all(32 <= ord(c) <= 126 for c in base), 'base')
    require(type(nonce) is str and re.fullmatch('[0-9a-f]{32}', nonce)
            and type(boot) is str and re.fullmatch(
                '[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', boot), 'binding')
    require(type(observer_sha256) is str and
            re.fullmatch('[0-9a-f]{64}', observer_sha256), 'observer pin')
    final = finite_json(final_bytes, cap=16384)
    require(set(final) == {'schema', 'case_nonce', 'registered_boot', 'reasons',
        'qualification_candidate', 'guardian_return_allowed', 'retained_evidence_sha256',
        'incremental_journal_complete'}, 'final keys')
    require(final['schema'] == 'd16-held-final-v1' and final['case_nonce'] == nonce
            and final['registered_boot'] == boot, 'final binding')
    require(type(final['reasons']) is list and len(final['reasons']) <= 64
            and all(type(x) is str and 0 < len(x) <= 1024 for x in final['reasons']), 'reasons')
    for key in ('qualification_candidate', 'guardian_return_allowed', 'incremental_journal_complete'):
        require(type(final[key]) is bool, 'boolean')
    require(final['guardian_return_allowed'] and final['incremental_journal_complete'], 'guardian incomplete')
    require(not final['qualification_candidate'] or not final['reasons'], 'qualification invariant')
    require(type(retained_bytes) is bytes and len(retained_bytes) <= 33554432
            and final['retained_evidence_sha256'] == hashlib.sha256(retained_bytes).hexdigest(), 'retained digest')
    expected = b'D16-HELD-FINAL ' + nonce.encode() + b' ' + hashlib.sha256(final_bytes).hexdigest().encode() + b'\n'
    require(type(final_frame) is bytes and final_frame == expected, 'frame')
    retained = _tags(finite_json(retained_bytes, cap=33554432))
    require(retained.get('schema') == 'd16-held-host-retained-v1', 'retained schema')
    ready = finite_json(ready_bytes, cap=16384)
    require(ready.get('schema') == 'd16-held-ready-v1' and ready.get('case_nonce') == nonce
            and ready.get('registered_boot') == boot and retained.get('ready') == ready_bytes,
            'ready binding')
    roles = retained.get('roles')
    require(type(roles) is dict and set(roles) == {'fake', 'writer', 'owner'}
            and roles == ready.get('roles'), 'roles')
    require(ready.get('sealed_registration_sha256') ==
            hashlib.sha256(packed(roles)).hexdigest(), 'registration digest')
    for role in roles.values():
        require(type(role) is dict and role.get('uid') == 503 and type(role.get('uid')) is int,
                'role uid')
        _identity({k: v for k, v in role.items() if k != 'uid'}, 'role')
        require(role['boot'] == boot, 'role boot')
    require(len({x['pid'] for x in roles.values()}) == 3, 'role pid alias')
    originals = retained.get('originals')
    require(type(originals) is list and 4 <= len(originals) <= 512, 'originals')
    observer = retained.get('observer')
    require(not final['qualification_candidate'] or type(observer) is dict,
            'healthy observer block')
    observer_entries = [x for x in originals if x.get('kind') == 'observer']
    require(len(observer_entries) <= 1, 'observer originals')
    for item in originals:
        _owned(item, observer=observer is not None and item.get('kind') == 'observer')
    require(len({x['original'] for x in originals}) == len(originals), 'original alias')
    require(len(observer_entries) == 1, 'observer enrollment')
    if observer is not None:
        require(len(observer_entries) == 1, 'observer original')
        require(observer.get('capture_complete') is True and observer.get('pending_helpers') == []
                and observer.get('stdout_eof') is True and observer.get('stderr_eof') is True
                and observer.get('stdin_closed') is True
                and _int(observer.get('wait_result'), -255, 255),
                'observer custody')
        recorded = retained.get('observer_recorded')
        require(type(recorded) is list and len(recorded) == 3
                and all(_int(x) for x in recorded)
                and recorded == [len(observer['stdout']), len(observer['stderr']),
                                 len(observer['exchanges'])], 'observer recorded')
        raw = observer.get('stdout')
        require(type(raw) is bytes and len(raw) <= 16777216 and
                (not raw or raw.endswith(b'\n')) and b'refused pending-helper' not in raw,
                'observer pending capture')
        if final['qualification_candidate']:
            require(observer['wait_result'] == 0 and observer.get('stderr') == b''
                    and observer.get('errors') == [] and retained.get('observer_fault') is False,
                    'observer cleanliness')
    else:
        raw = observer_entries[0].get('stdout')
        require(type(raw) is bytes and len(raw) <= 16777216
                and (not raw or raw.endswith(b'\n'))
                and b'refused pending-helper' not in raw, 'owned observer capture')
    if require_raw_guardian_roster:
        _raw_roster(retained, originals, observer)
    evidence = retained['census']['final_evidence']
    require(type(evidence) is dict and set(evidence) ==
            {'rows', 'sessions', 'vanished', 'before', 'after'}, 'final census')
    sweeps = retained.get('session_evidence')
    require(type(sweeps) is list and sweeps and sweeps[-1] == {
        'rows': evidence['rows'], 'sessions': evidence['sessions'],
        'vanished': evidence['vanished'], 'error': None}, 'session corroboration')
    first, scan, holder, last = originals[-4:]
    _command(first, BOOT, 0)
    _command(scan, NUMERIC, 0)
    _command(holder, ['/usr/sbin/lsof', '-t', '+D', base + '/state'], 1)
    _command(last, BOOT, 0)
    require(holder['stdout'] == b'', 'holders')
    for item, key in ((first, 'before'), (last, 'after')):
        receipt = dict(start_ns=item['start_ns'], end_ns=item['end_ns'], argv=item['argv'],
            stdout=item['stdout'], stderr=item['stderr'], exit_status=item['wait_result'],
            stdout_eof=item['stdout_eof'], stderr_eof=item['stderr_eof'])
        require(evidence[key] == receipt, 'boot original binding')
        _probe(receipt, boot)
    require(all(a['end_ns'] < b['start_ns'] for a, b in zip(originals[-4:], originals[-3:])),
            'final command order')
    rows, sessions, vanished = evidence['rows'], evidence['sessions'], evidence['vanished']
    require(rows == {pid: list(row) for pid, row in numeric(scan['stdout']).items()} and type(sessions) is dict and type(vanished) is list
            and all(_int(x, 1, 2**31-1) for x in vanished)
            and len(set(vanished)) == len(vanished) and not set(sessions) & set(vanished)
            and set(sessions) | set(vanished) == set(rows), 'complete census')
    historical = retained.get('historical')
    require(type(historical) is list and len(historical) <= 256 and historical == sorted(set(historical))
            and all(_int(x, 2, 2**31-1) for x in historical)
            and {r['pid'] for r in roles.values()} <= set(historical)
            and not set(historical) & set(rows)
            and all(row[0] not in set(historical) for row in rows.values()),
            'historical absence')
    require(all(_int(s, 0, 2**31-1) and s not in {r['session'] for r in roles.values()}
                for s in sessions.values()) and all(row[1] not in {r['pgid'] for r in roles.values()}
                for row in rows.values()), 'group/session reuse')
    observations = retained.get('observations')
    require(type(observations) is list and len(observations) <= 256, 'observations')
    absent = {}
    for item in observations:
        bracket = item['bracket']
        require(bracket.get('observer_sha256') == observer_sha256, 'observation observer pin')
        decoded = item.get('decoded')
        if decoded is None:
            continue
        role = decoded['role']
        require(role in roles, 'observation role')
        pin = dict(case_id=nonce, observer_sha256=observer_sha256,
            sealed_registration_sha256=ready['sealed_registration_sha256'], role=role,
            identity={k:v for k,v in roles[role].items() if k != 'uid'})
        actual = decode_observation(pin, bracket)
        require(actual == decoded, 'observation decode')
        if actual['status'] == 'observed_absent':
            absent.setdefault(role, actual)
    require(not final['qualification_candidate'] or (set(absent) == set(roles) and
            absent['fake']['end_ns'] < absent['writer']['start_ns'] and
            absent['writer']['end_ns'] < absent['owner']['start_ns'] and
            absent['owner']['end_ns'] < first['start_ns']), 'ordered absence')
    return FinalReceipt(final_bytes, nonce, boot, True, final['qualification_candidate'], True)


def _raw_roster(retained, originals, observer):
    rows = retained.get('raw_guardian_roster')
    require(type(rows) is list and len(rows) == len(originals) <= 258, 'raw roster size')
    require(all(type(x) is dict for x in rows), 'raw roster rows')
    require(len({x.get('original') for x in rows}) == len(rows)
            and len({x.get('pid') for x in rows}) == len(rows), 'raw roster duplicate')
    by_original = {x['original']: x for x in rows}
    require(set(by_original) == {x['original'] for x in originals}, 'raw roster membership')
    keys = {'original', 'pid', 'raw_result', 'returncode', 'refused', 'reason',
            'refusal_recorder_error', 'recorder_error', 'events'}
    for item in originals:
        row = by_original[item['original']]
        require(item.get('native_wait') == row, 'raw retained projection agreement')
        require(set(row) == keys and type(row['pid']) is int and row['pid'] == item['pid']
                and row['refused'] is False and row['reason'] is None
                and row['refusal_recorder_error'] is None and row['recorder_error'] is None,
                'raw roster provenance')
        code = terminal(row['raw_result'], item['pid'])
        require(type(row['returncode']) is int and row['returncode'] == code,
                'raw decoded agreement')
        capture = observer if item['kind'] == 'observer' and observer is not None else item
        require(capture.get('stdout_eof') is True and capture.get('stderr_eof') is True
                and type(capture.get('wait_result')) is int and capture['wait_result'] == code,
                'raw capture agreement')
        if capture.get('early_exit_result') is not None:
            require(type(capture['early_exit_result']) is int
                    and capture['early_exit_result'] == code, 'observer early agreement')
        events = row['events']
        require(type(events) is dict and set(events) == {'native-wait'}
                and events['native-wait'] == {'pid': item['pid'], 'raw': row['raw_result'],
                                             'returncode': code}, 'raw terminal event')


def decode_final_evidence(**inputs):
    """Refuse malformed or incomplete evidence; caller retains all original bytes."""
    try:
        return _decode(**inputs)
    except (ValueError, TypeError, KeyError, IndexError, AttributeError, OverflowError,
            RecursionError) as exc:
        raise CustodyError('final evidence malformed or inconsistent') from exc
