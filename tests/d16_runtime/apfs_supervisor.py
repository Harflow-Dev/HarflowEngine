"""Original-handle supervisor; uncertainty closes control without signalling."""
import hashlib
import json
import os
from pathlib import Path
import selectors
import subprocess
import time
from .policy import CustodyError
from .protocol import finite_json
from .recovery_packet import STUB

BOOTSTRAP = '''import hashlib,json,os,pathlib,stat,sys
root=pathlib.Path(sys.argv[1])
def read(path,cap):
 fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
 try:
  st=os.fstat(fd)
  assert stat.S_ISREG(st.st_mode) and st.st_uid==503 and st.st_nlink==1 and 0<st.st_size<=cap
  data=os.read(fd,cap+1)
  after=os.fstat(fd); keys=('st_dev','st_ino','st_mode','st_uid','st_nlink','st_size','st_mtime_ns','st_ctime_ns')
  assert len(data)==st.st_size and all(getattr(st,k)==getattr(after,k) for k in keys)
  return data
 finally: os.close(fd)
selected=read(root/'packet.json',65536)
assert hashlib.sha256(selected).hexdigest()==sys.argv[3]
packet=json.loads(selected); source=root/'harness'/'d16_runtime'
assert {p.name:hashlib.sha256(read(p,131072)).hexdigest() for p in source.glob('*.py')}==packet['source_manifest']
sys.path.insert(0,str(root/'harness'))
from d16_runtime.apfs_worker import run
raise SystemExit(run(int(sys.argv[2]),sys.argv[3]))'''


def start(base, role, digest, overall, config, *, popen=subprocess.Popen,
          clock=time.monotonic, registry=None, on_spawn=None, guard=None):
    if role not in ('volume', 'settlement') or clock() >= overall:
        raise CustodyError('worker launch phase/deadline')
    read_fd, write_fd = os.pipe()
    child = None
    try:
        argv = [STUB, '-I', '-S', '-u', '-c', BOOTSTRAP, str(base), str(read_fd), digest]
        env = dict(PATH='/usr/bin:/bin', HOME=str(Path(base) / 'home'),
                   TMPDIR=str(Path(base) / 'tmp'), LC_ALL='C')
        if guard is not None:
            guard()
        if clock() >= overall:
            raise CustodyError('worker launch overall expired')
        child = popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                      stderr=subprocess.PIPE, close_fds=True, pass_fds=(read_fd,),
                      start_new_session=True, cwd=base, env=env, bufsize=0)
        if registry is not None:
            registry.append(child)
        if on_spawn is not None:
            on_spawn(child)
        if guard is not None:
            guard()
        os.close(read_fd)
        read_fd = None
        data = json.dumps(dict(digest=digest, base=str(base), role=role,
                               overall=overall, config=config)).encode() + b'\n'
        os.set_blocking(write_fd, False)
        if len(data) > 8192 or os.write(write_fd, data) != len(data):
            raise CustodyError('worker start frame cap/short write')
        return child, write_fd
    except Exception:
        if write_fd is not None:
            os.close(write_fd)
        # The original child handle remains in caller-owned registry even on start failure.
        if child is not None:
            raise CustodyError('worker start frame unresolved; original handle requires preservation')
        raise
    finally:
        if read_fd is not None:
            os.close(read_fd)


def monitor(child, control_fd, role, overall, journal, *, clock=time.monotonic, phase_deadline=None):
    selector = None
    buffers, records, total = [bytearray(), bytearray()], [], 0
    deadline = min(overall, phase_deadline if phase_deadline is not None else clock() + (240 if role == 'volume' else 220))
    error, code, terminal_form = None, None, None
    try:
        selector = selectors.DefaultSelector()
        for index, stream in enumerate((child.stdout, child.stderr)):
            os.set_blocking(stream.fileno(), False)
            selector.register(stream, selectors.EVENT_READ, index)
        while child.poll() is None or selector.get_map():
            if clock() >= deadline:
                raise CustodyError('worker supervisor immutable deadline')
            for key, _ in selector.select(min(.02, max(0, deadline - clock()))):
                chunk = os.read(key.fileobj.fileno(), 8192)
                if not chunk:
                    selector.unregister(key.fileobj)
                    key.fileobj.close()
                    continue
                total += len(chunk)
                if total > 256 * 1024:
                    raise CustodyError('worker aggregate output cap')
                buffers[key.data].extend(chunk)
                if key.data == 1:
                    raise CustodyError('worker stderr evidence; preserve')
                if len(buffers[0]) > 8192 and b'\n' not in buffers[0][:8192]:
                    raise CustodyError('worker record cap')
                while b'\n' in buffers[0]:
                    row, _, rest = buffers[0].partition(b'\n')
                    buffers[0] = bytearray(rest)
                    if clock() >= deadline:
                        raise CustodyError('record received after active phase deadline')
                    if terminal_form is not None:
                        raise CustodyError('worker record after final')
                    value = finite_json(bytes(row), cap=8192)
                    if len(records) >= 5:
                        raise CustodyError('worker record count')
                    records.append(value)
                    journal('worker-record', role=role, pid=child.pid, value=value)
                    if clock() >= deadline:
                        raise CustodyError('record journal crossed active phase deadline')
                    deadline = _record_deadline(records, role, child.pid, overall, deadline, clock())
                    if value.get('event') == 'final':
                        terminal_form = 'preserved' if value['result'].get('status') == 'preserved' else 'success'
        if buffers[0] or buffers[1]:
            raise CustodyError('worker partial output')
        if clock() >= deadline:
            raise CustodyError('worker terminal wait deadline')
        code = child.wait(timeout=max(.001, min(.02, deadline - clock())))
        if clock() >= deadline:
            raise CustodyError('worker actual wait late')
        if terminal_form is None:
            raise CustodyError('worker actual wait/final record inconsistent')
        if code != (1 if terminal_form == 'preserved' else 0):
            raise CustodyError('worker actual wait/final record inconsistent')
        return records[-1]
    except Exception as exc:
        error = str(exc)
        raise
    finally:
        os.close(control_fd)
        if selector is not None:
            selector.close()
        journal('worker-wait', role=role, pid=child.pid, actual_wait=code,
                observed_exit=child.poll(), error=error, no_signal=True,
                original_handle_retained=code is None)


def _record_deadline(records, role, pid, overall, current, now):
    value = records[-1]
    phases = ['setup', 'pressure', 'restoration'] if role == 'volume' else ['settlement']
    durations = {'setup': 240, 'pressure': 90, 'restoration': 30, 'settlement': 220}
    index = len(records) - 1
    if index == 0:
        if value != dict(event='ready', role=role, pid=pid, overall=overall):
            raise CustodyError('worker ready differs')
    elif any(r.get('event') == 'final' for r in records[:-1]):
        raise CustodyError('worker record after final')
    elif value.get('event') == 'final':
        announced = {r['phase']: r['deadline'] for r in records[1:-1]}
        if (set(value) != {'event', 'role', 'result', 'journal_sha256', 'journal_bytes', 'phase_deadlines'}
                or value['role'] != role or value['phase_deadlines'] != announced
                or type(value['result']) is not dict):
            raise CustodyError('worker final fields/deadlines differ')
        result = value['result']
        preserved = result.get('status') == 'preserved'
        expected = 'restored' if role == 'volume' else 'detached'
        if preserved:
            if (set(result) != {'status', 'role', 'error'} or result['role'] != role
                    or type(result['error']) is not str):
                raise CustodyError('worker preserved result differs')
        elif index != len(phases) + 1 or result.get('status') != expected:
            raise CustodyError('worker success before complete phases/result differs')
    elif index <= len(phases):
        phase = phases[index - 1]
        if (set(value) != {'event', 'role', 'phase', 'deadline'}
                or value['event'] != 'phase' or value['role'] != role or value['phase'] != phase
                or type(value['deadline']) not in (int, float)
                or not now < value['deadline'] <= min(overall, now + durations[phase])):
            raise CustodyError('worker immutable phase admission differs')
        return value['deadline']
    else:
        raise CustodyError('unexpected worker protocol record')
    return current


def verify_final(base, role, final):
    path = Path(base) / (role + '-evidence') / 'mounted-commands.jsonl'
    from .apfs_packet import read_bound
    data = read_bound(path, 2 * 1024 ** 2)
    if (len(data) != final['journal_bytes'] or hashlib.sha256(data).hexdigest() != final['journal_sha256']):
        raise CustodyError('worker journal incomplete/digest differs')
    rows = [finite_json(row, cap=2 * 1024 ** 2) for row in data.splitlines()]
    if final['result'].get('status') == 'preserved':
        return _verify_preserved(rows, role, final['result'])
    complete = [r for r in rows if r.get('event') == 'worker-complete']
    if (len(complete) != 1 or complete[0].get('result') != final['result']
            or any(r.get('event') == 'worker-preserved' for r in rows)
            or any(r.get('unresolved') or r.get('timed_out') or r.get('overflow') for r in rows)):
        raise CustodyError('worker journal result/custody differs')
    expected = 'restored' if role == 'volume' else 'detached'
    if final['result'].get('status') != expected or rows[-1].get('event') != 'controller-close':
        raise CustodyError('worker closure/result differs')
    return final['result']


class PreservedWorkerError(CustodyError):
    """A journal-verified preserved terminal following an original exit-1 wait."""
    def __init__(self, role, result, unresolved_pids):
        super().__init__('worker preserved: ' + result['error'])
        self.role = role
        self.result = result
        self.unresolved_pids = unresolved_pids


def _verify_preserved(rows, role, result):
    terminals = [i for i, row in enumerate(rows) if row.get('event') == 'worker-preserved']
    if (any(row.get('event') == 'worker-complete' for row in rows)
            or terminals != [len(rows) - 2]
            or len(rows) < 2 or rows[-1].get('event') != 'controller-close'
            or any(row.get('event') == 'controller-close' for row in rows[:-1])):
        raise CustodyError('worker preserved terminal audit differs')
    terminal = rows[-2]
    if (set(result) != {'status', 'role', 'error'} or result['status'] != 'preserved'
            or result['role'] != role or type(result['error']) is not str
            or any(terminal.get(key) != value for key, value in result.items())
            or type(rows[-1].get('unresolved_pids')) is not list):
        raise CustodyError('worker preserved result/closure differs')
    raise PreservedWorkerError(role, result, rows[-1]['unresolved_pids'])
