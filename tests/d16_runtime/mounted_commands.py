"""Durable host-command custody; timeout never permits another effect."""
import json
import hashlib
import os
from pathlib import Path
import selectors
import plistlib
import subprocess
import time
from .case import encode
from .policy import CustodyError

CAP = 1024 * 1024


class HostCommands:
    def __init__(self, base, environment, *, popen=None, clock=None, sleeper=None):
        self.base, self.environment = Path(base) if base is not None else None, environment
        self.popen, self.clock = popen or subprocess.Popen, clock or time.monotonic
        self.sleeper = sleeper or time.sleep
        self.children, self.failed, self.boot = [], False, None
        self.info_scope = None
        self.events = []
        self.audit_failure = None
        self.log = ((self.base / 'mounted-commands.jsonl').open('x', encoding='utf-8')
                    if self.base is not None else None)

    def journal(self, event, **value):
        record = dict(event=event, at=self.clock(), **value)
        self.events.append(record)
        if self.log is not None:
            self.log.write(json.dumps(record, default=encode) + '\n')
            self.log.flush()
            os.fsync(self.log.fileno())

    def run(self, argv, timeout, stdin=b'', allowed=(0,), *, probe=False):
        if self.failed and not probe:
            raise CustodyError('previous host command unresolved or failed; preserve')
        if not 0 < timeout <= 30 or len(stdin) > 1024:
            raise CustodyError('host command limits')
        self._record('intent', argv=argv, timeout=timeout, stdin_hex=stdin.hex(),
                     environment=self.environment, command_boot=self.boot)
        if self.audit_failure is not None:
            raise CustodyError('host command intent audit failed; no spawn')
        deadline = self.clock() + timeout
        child = self.popen(argv, stdin=subprocess.PIPE if stdin else subprocess.DEVNULL,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=self.environment,
                           close_fds=True, bufsize=0)
        self.children.append(child)
        self._record('spawn', argv=argv, pid=child.pid, command_boot=self.boot,
                     start_evidence='not sampled before deadline')
        if stdin:
            try:
                child.stdin.write(stdin)
                child.stdin.close()
            except OSError as exc:
                self.failed = True
                self._record('stdin-failure', pid=child.pid, error=str(exc))
        return self._collect(child, argv, timeout, allowed, probe, deadline=deadline)

    def _record(self, event, **value):
        """Audit failures poison progress without abandoning an owned child."""
        try:
            self.journal(event, **value)
        except Exception as exc:
            self.failed = True
            self.audit_failure = str(exc)
            self.events.append(dict(event=event, **value, durable=False, audit_error=str(exc)))

    def _collect(self, child, argv, timeout, allowed, probe, *, deadline=None):
        output, size, overflow, timed_out = [bytearray(), bytearray()], 0, False, False
        deadline = deadline if deadline is not None else self.clock() + timeout
        selector = selectors.DefaultSelector()
        for index, stream in enumerate((child.stdout, child.stderr)):
            os.set_blocking(stream.fileno(), False)
            selector.register(stream, selectors.EVENT_READ, index)
        while child.poll() is None or selector.get_map():
            now = self.clock()
            if now >= deadline:
                if not timed_out:
                    timed_out = True
                    self._record('deadline', pid=child.pid, actual_exit=child.poll())
                if now >= deadline + 5:
                    break
            for key, _ in selector.select(min(.02, max(0, deadline + 5 - now))):
                chunk = os.read(key.fileobj.fileno(), 65536)
                if not chunk:
                    selector.unregister(key.fileobj)
                    key.fileobj.close()
                else:
                    room = max(0, CAP - size)
                    output[key.data].extend(chunk[:room])
                    size += len(chunk)
                    overflow = overflow or size > CAP
        selector.close()
        code = child.poll()
        if code is not None:
            code = child.wait(timeout=.001)
        result = dict(argv=argv, pid=child.pid, code=code,
                      stdout=bytes(output[0]), stderr=bytes(output[1]))
        stdout = self._journal_stdout(argv, result['stdout'])
        self._record('wait', argv=argv, pid=child.pid, actual_exit=code, timed_out=timed_out,
                     overflow=overflow, stdout=stdout,
                     stderr_hex=result['stderr'].hex(), unresolved=code is None,
                     handle_retained_until_wrapper_exit=code is None)
        warning = b'warning' in result['stdout'].lower()
        if (timed_out or overflow or code not in allowed or result['stderr'] or warning
                or self.audit_failure is not None or (self.failed and not probe)):
            self.failed = True
            if code is None and not probe:
                try:
                    self.run(['/bin/ps', '-p', str(child.pid), '-o', 'pid=,uid=,lstart=,comm='],
                             8, allowed=(0, 1), probe=True)
                except Exception as exc:
                    self._record('timeout-metadata-unknown', pid=child.pid, error=str(exc))
            raise CustodyError('host command timeout/cap/warning/exit; preserve')
        return result

    def _journal_stdout(self, argv, data):
        if argv == ['/bin/ps', '-axo', 'pid=,ppid=,pgid=']:
            return dict(sha256=hashlib.sha256(data).hexdigest(), bytes=len(data), global_rows_redacted=True)
        if argv[:3] != ['/usr/bin/hdiutil', 'info', '-plist']:
            return dict(hex=data.hex())
        result = dict(sha256=hashlib.sha256(data).hexdigest(), bytes=len(data), filtered_rows=[])
        try:
            info = plistlib.loads(data)
            backing, mount = self.info_scope
            result['filtered_rows'] = [row for row in info.get('images', [])
                if row.get('image-path') == backing or any(
                    e.get('mount-point') == mount for e in row.get('system-entities', []))]
        except Exception:
            result['parse_or_scope_unknown'] = True
        return result

    def close(self):
        try:
            self._record('controller-close', unresolved_pids=[c.pid for c in self.children if c.poll() is None],
                         surviving_handle_custody='ends when wrapper exits; no signal or detach')
        finally:
            if self.log is not None:
                self.log.close()
        if self.audit_failure is not None:
            raise CustodyError('host command audit failed; in-memory custody only; preserve')
