"""Independent public watcher checks with an ordinary, scratch-only writer."""
import base64
import json
import os
from pathlib import Path
import select
import subprocess
import time

from ..oracles import ConformanceError, read_regular, strict_json
from ..watch_oracle import validate_watch_result
from .seams import SeamRequired, require


def watch(c, cursor=None, wait=0, *, on_spawn=None):
    argv = ['task-list-watch', '--wait-seconds', str(wait), '--json']
    if cursor is not None:
        argv += ['--cursor', cursor]
    if hasattr(c.seam, '_guard'):
        c.seam._guard()
    reply = c.seam.engine.command(argv, **({'on_spawn': on_spawn} if on_spawn else {}))
    c.seam.operations.append({'argv': argv, **reply})
    document = reply.get('document')
    if (reply['exit_code'] == 1 and isinstance(document, dict) and 'result' not in document
            and isinstance(document.get('error'), dict)
            and document['error'].get('code') == 'task_list_watch_cursor_invalid'):
        raise WatchCursorControlRefused('watch cursor was refused')
    require(reply['exit_code'] == 0, 'watch unexpectedly refused', 'contract')
    require(isinstance(document, dict), 'watch success has no JSON document', 'contract')
    raw = read_regular(reply['process']['streams']['stdout']['path'])
    return validate_watch_result(reply['document'].get('result'), raw), reply['process']


def duration(record):
    return record['ended_monotonic'] - record['started_monotonic']


def cursor_data(token):
    require(isinstance(token, str) and bool(token), 'cursor outside decoding bound')
    try:
        raw = token.encode('utf-8')
    except UnicodeError as exc:
        raise ConformanceError('cursor transport is not UTF-8') from exc
    require(len(raw) <= 2048, 'cursor outside decoding bound')
    try:
        data = strict_json(base64.b64decode(raw, altchars=b'-_', validate=True))
        require(isinstance(data, dict) and all(k in data for k in ('scope', 'root', 'epoch', 'revision')),
                'opaque cursor has no known JSON controls')
        require(type(data['revision']) is int, 'unknown cursor revision')
        return data
    except (ConformanceError, ValueError, UnicodeError) as exc:
        raise WatchControlsUnavailable('opaque non-JSON cursor controls unverified') from exc


def encode_cursor(data):
    value = base64.urlsafe_b64encode(json.dumps(data, separators=(',', ':')).encode()).decode()
    require(len(value.encode()) <= 2048, 'controlled cursor too large')
    return value


def settle(c, token, wait=1, attempts=5):
    for _ in range(attempts):
        result, record = watch(c, token, wait)
        require(duration(record) <= wait + 2, 'watch exceeded wait plus overhead', 'contract')
        if result['state'] == 'timeout':
            require(duration(record) >= wait, 'continuous timeout returned early', 'contract')
            require(result['cursor'] == token or cursor_data(result['cursor']) == cursor_data(token),
                    'timeout changed continuous boundary', 'contract')
            return result['cursor']
        if result['state'] == 'unavailable' and result.get('reason') == 'observation_unavailable':
            raise WatchObservationUnavailable('watch source explicitly reported observation_unavailable')
        require(result['state'] == 'changed', 'settled watch was neither timeout nor healthy changed', 'contract')
        token = result['cursor']
    raise WatchQuiescenceUnavailable('continuous timeout quiescence unverified')


def scratch_environment(engine):
    anchor = engine.cwd.parent.resolve(strict=True)
    for name in ('HOME', 'TMPDIR', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'HARFLOW_STATE_ROOT'):
        path = Path(engine.env[name])
        require(path.is_absolute() and path.resolve().is_relative_to(anchor) and path.resolve() != anchor,
                'effective environment escapes fresh scratch hierarchy: ' + name)
        require(not any(p.is_symlink() for p in (path, *path.parents)), 'scratch environment contains symlink')
    require(anchor != Path.home().resolve(), 'scratch hierarchy is active HOME')


class WatchCursorControlRefused(ConformanceError):
    """A well-formed cursor refusal, for the unchanged encoding control only."""


class WatchEvidenceUnavailable(ConformanceError):
    """A specific independent observation could not be established."""


class WatchObservationUnavailable(WatchEvidenceUnavailable):
    pass


class WatchQuiescenceUnavailable(WatchEvidenceUnavailable):
    pass


class WatchControlsUnavailable(WatchEvidenceUnavailable):
    pass


def _held_wake(c, token, gate):
    """Witness and release inside the supervised direct-child spawn callback.

    Engine finishes its handshake before spawning this child. The callback never
    escapes with an observer error: the same supervisor captures and reaps its
    child before that error is raised to the case or cleanup can begin.
    """
    engine = c.seam.engine
    evidence, errors = {'samples': []}, []

    def spawned(pid, ledger):
        queue = None
        try:
            expected = [*engine.target.command, 'task-list-watch', '--wait-seconds', '15', '--json', '--cursor', token]
            require(ledger['argv'] == expected and ledger['pid'] == pid, 'watch direct child identity mismatch')
            evidence.update(direct_pid=pid, spawn=ledger)
            try:
                queue = select.kqueue()
                queue.control([select.kevent(pid, filter=select.KQ_FILTER_PROC,
                                           flags=select.KQ_EV_ADD | select.KQ_EV_ONESHOT,
                                           fflags=select.KQ_NOTE_EXIT)], 0, 0)
            except (AttributeError, OSError) as exc:
                raise WatchObservationUnavailable('direct-child exit observation unavailable') from exc
            root = Path(engine.env['HARFLOW_STATE_ROOT'])
            source = root / ('store.sqlite3' if (root / 'store.sqlite3').is_file() else '.harflow-store.lock')
            evidence['source'] = str(source)
            deadline = ledger['started_monotonic'] + 5
            for _ in range(2):
                while True:
                    if queue.control(None, 1, 0):
                        evidence['early_changed'] = True
                        return
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise WatchObservationUnavailable('direct watch child session descriptor unobserved within readiness bound')
                    try:
                        done = subprocess.run(['/usr/sbin/lsof', '-a', '-p', str(pid), '-Fn', '--', str(source)],
                                              stdin=subprocess.DEVNULL, capture_output=True,
                                              timeout=min(2, remaining), env={'PATH': '/usr/bin:/bin'})
                    except OSError as exc:
                        raise WatchObservationUnavailable('session descriptor observer unavailable') from exc
                    if done.returncode == 0 and ('n' + str(source)).encode() in done.stdout.splitlines():
                        break
                    time.sleep(min(.05, max(0, deadline - time.monotonic())))
                evidence['samples'].append({'monotonic': time.monotonic(), 'stdout': done.stdout[:65536].decode(errors='replace')})
                time.sleep(.06)
            if queue.control(None, 1, 0):
                evidence['early_changed'] = True
                return
            if time.monotonic() >= deadline:
                raise WatchObservationUnavailable('watch readiness exceeded direct-child deadline')
            evidence.update(pending_before_release=True, pending_method='dedicated non-reaping kqueue NOTE_EXIT')
            evidence['release_monotonic'] = time.monotonic()
            with open(gate, 'xb') as stream:
                stream.write(b'caller-selected release\n')
                stream.flush()
            evidence['gate_write_completed_monotonic'] = time.monotonic()
        except Exception as exc:
            # Returning lets the one supervisor retain ownership through exit and pipe drain.
            errors.append(exc)
        finally:
            if queue is not None:
                try:
                    queue.close()
                except Exception as exc:
                    errors.append(exc)

    result, record = watch(c, token, 15, on_spawn=spawned)
    if errors:
        raise errors[0]
    require('direct_pid' in evidence, 'watch direct child spawn callback was not observed')
    evidence['reply_monotonic'] = record['ended_monotonic']
    if evidence.get('early_changed'):
        require(result['state'] == 'changed', 'early watcher completion was not healthy changed')
    else:
        require('gate_write_completed_monotonic' in evidence, 'watch returned without checked gate write')
        require(record['ended_monotonic'] >= evidence['gate_write_completed_monotonic'], 'watch replied before release')
    return result, record, evidence


class WatchValidationFailure(ConformanceError):
    """A failed watcher check with independently completed observations retained."""

    def __init__(self, message, partial):
        super().__init__(message)
        self.partial = partial


def _refusal(c, argv, code, rc=1):
    if hasattr(c.seam, '_guard'):
        c.seam._guard()
    reply = c.seam.engine.command(['task-list-watch', *argv, '--json'])
    c.seam.operations.append({'argv': ['task-list-watch', *argv], **reply})
    document = reply.get('document')
    error = document.get('error') if isinstance(document, dict) else None
    actual_code = error.get('code') if isinstance(error, dict) else None
    valid = (reply['exit_code'] == rc and isinstance(document, dict) and 'result' not in document
             and actual_code == code)
    if not valid:
        stderr_path = reply.get('process', {}).get('streams', {}).get('stderr', {}).get('path')
        stderr = read_regular(stderr_path)[:2048].decode('utf-8', errors='replace') if stderr_path else '<capture unavailable>'
        actual = 'no document' if document is None else repr(actual_code)
        raise ConformanceError(f'watch negative control expected rc={rc}, error.code={code!r}; '
                               f'actual rc={reply["exit_code"]}, error.code={actual}; '
                               f'bounded stderr={stderr!r} [contract]')



def task_list_watch(c):
    evidence = {'cursor_mutations_verified': [],
                'cursor_mutations_unverified': ['scope', 'root', 'epoch', 'ahead'],
                'open_reclaimed_retries': []}
    try:
        return _task_list_watch(c, evidence)
    except WatchEvidenceUnavailable as error:
        exc = SeamRequired(str(error))
        exc.partial = evidence
        raise exc from error


def _task_list_watch(c, evidence):
    from .cases import _root_entries, pre_state_of

    seam = c.seam
    if getattr(seam, 'engine', None) is None:
        raise SeamRequired('watch requires pinned ordinary writer; injection is unverified')
    scratch_environment(seam.engine)
    root = Path(seam.engine.env['HARFLOW_STATE_ROOT'])
    pre = pre_state_of(root)
    before = _root_entries(root) if root.exists() else None
    if pre == 'stray':
        _refusal(c, ['--wait-seconds', '0'], 'state_incompatible')
    else:
        result, record = watch(c)
        require(all(result.get(k) == v for k, v in {'state': 'unavailable', 'cursor': None, 'reason': 'state_missing'}.items()),
                'uninitialized watch did not report state_missing', 'contract')
        require(duration(record) <= 2, 'zero-wait initial observation exceeded bound')
    require((_root_entries(root) if root.exists() else None) == before, 'watch changed initial root', 'contract')
    if pre == 'stray' or seam.name != 'path-fake':
        exc = SeamRequired('ordinary PATH-fake writer unavailable on this root/seam')
        exc.partial = {'pre_state': pre, 'initial_root_unchanged': True}
        raise exc
    gate = seam.workspace / 'watch-release'
    task = seam.launch('hold', gate=str(gate))
    require(c.status(task)['status'] == 'running' and seam.alive(task['fake']) and seam.alive(task['owner']),
            'ordinary held writer lacks public/OS running evidence')
    evidence.update(pre_state=pre, initial_root_unchanged=True)
    for attempt in range(3):
        initial, record = watch(c, wait=30)
        if initial['state'] != 'reset' or initial.get('reason') != 'open_reclaimed':
            break
        evidence['open_reclaimed_retries'].append({'result': initial, 'process': record})
    if initial['state'] == 'reset' and initial.get('reason') == 'open_reclaimed':
        raise WatchQuiescenceUnavailable('no-cursor open_reclaimed retry budget exhausted')
    require(initial['state'] == 'baseline' and duration(record) < 5, 'no-cursor baseline was not immediate', 'contract')
    token = settle(c, initial['cursor'])
    early = []
    evidence['early_changed_retries'] = early
    for _ in range(4):
        prior = cursor_data(token)
        result, record, wake = _held_wake(c, token, gate)
        if not wake.get('early_changed'):
            break
        early.append(wake)
        token = settle(c, result['cursor'])
    else:
        raise WatchQuiescenceUnavailable('causal writer wake unverified after early changed retries')
    wake['early_changed_retries'] = early
    require(result['state'] == 'changed', 'writer release did not wake changed', 'contract')
    require(record['ended_monotonic'] - wake['release_monotonic'] < 5 and duration(record) < 15,
            'writer wake waited for ceiling', 'contract')
    current = cursor_data(result['cursor'])
    require((current['root'], current['epoch']) == (prior['root'], prior['epoch']) and current['revision'] > prior['revision'],
            'quiescent writer wake did not advance same-epoch revision')
    evidence.update(wake=wake, causal_wake_verified=True)
    c.terminal(task)
    evidence.update(terminal_completed_drained=True, **seam.raw_evidence(task, completed=True))
    token = settle(c, result['cursor'], wait=2)
    zero, record = watch(c, token)
    require(zero['state'] in ('timeout', 'changed') and duration(record) <= 2, 'zero wait exceeded bound')
    fresh = settle(c, zero['cursor'])
    data = cursor_data(fresh)
    try:
        control, _ = watch(c, encode_cursor(data))
    except WatchCursorControlRefused as exc:
        raise WatchControlsUnavailable('JSON cursor roundtrip refused; targeted mutations unverified') from exc
    require(control['state'] in ('timeout', 'changed'), 'JSON cursor roundtrip returned unexpected state')
    evidence['cursor_roundtrip_verified'] = True
    for bad in ('!', base64.urlsafe_b64encode(b'not JSON').decode()):
        _refusal(c, ['--cursor', bad, '--wait-seconds', '0'], 'task_list_watch_cursor_invalid')
    for field in ('scope', 'root'):
        altered = {**data, field: ('0' * 32 if data[field] != '0' * 32 else '1' * 32) if field == 'root' else str(data[field]) + '-other'}
        _refusal(c, ['--cursor', encode_cursor(altered), '--wait-seconds', '0'], 'task_list_watch_cursor_invalid')
        evidence['cursor_mutations_verified'].append(field)
        evidence['cursor_mutations_unverified'].remove(field)
    for field, value, reason in (('epoch', '0' * 32 if data['epoch'] != '0' * 32 else '1' * 32, 'epoch_changed'),
                                 ('revision', data['revision'] + 1000000, 'discontinuity')):
        reset, _ = watch(c, encode_cursor({**data, field: value}))
        require(reset['state'] == 'reset' and reset.get('reason') == reason, 'cursor mutation reset reason differs', 'contract')
        boundary = cursor_data(reset['cursor'])
        require(boundary['root'] == data['root'] and boundary['epoch'] == data['epoch'] and boundary['revision'] >= data['revision'],
                'reset does not carry current boundary')
        mutation = 'ahead' if field == 'revision' else field
        evidence['cursor_mutations_verified'].append(mutation)
        evidence['cursor_mutations_unverified'].remove(mutation)
    verified = {**evidence, 'pre_state': pre, 'initial_root_unchanged': True, 'wake': wake,
                'terminal_completed_drained': True, 'settled_timeout_seconds': 2,
                'zero_wait_verified': True, 'cursor_roundtrip_verified': True,
                'cursor_mutations_verified': ['scope', 'root', 'epoch', 'ahead'],
                'usage_controls_verified': [], **seam.raw_evidence(task, completed=True)}
    try:
        for value in ('31', 'abc'):
            _refusal(c, ['--wait-seconds', value], 'usage', 2)
            verified['usage_controls_verified'].append(value)
    except ConformanceError as exc:
        raise WatchValidationFailure(str(exc), verified) from exc
    return verified
