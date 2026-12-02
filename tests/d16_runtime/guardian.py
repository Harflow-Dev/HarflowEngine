"""Detached guardian for finite healthy D16 custody checks; no filesystem faults."""
import json
import os
from pathlib import Path
import selectors
import socket
import sys
import time
from .binding import corroborate
from .output_control import driver_live, run_control
from .case import Audit, load_spec, pin
from .commands import Command
from .observer import Observer
from .policy import CustodyError
from .protocol import finite_json, read_record
from .registration import enroll, holders_clear, case_inventory_clear

GONE = {'dead', 'mismatch', 'exited'}


class Guardian:
    def __init__(self, spec):
        self.spec, self.base = spec, spec['base']
        self.deadline = time.monotonic() + 300
        self.audit = Audit(self.base)
        self.roles = None
        self.observer = None
        self.control = None
        self.launch = None
        self.launch_result = None
        self.commands = []
        self.driver = selectors.DefaultSelector()
        self.driver.register(sys.stdin, selectors.EVENT_READ)
        self.environment = dict(PATH=str(self.base / 'bin') + ':/usr/bin:/bin',
                                HOME=str(self.base / 'home'), TMPDIR=str(self.base / 'tmp'),
                                HARFLOW_STATE_ROOT=str(self.base / 'state'),
                                D16_CONTROL_SOCKET=str(self.base / 'control.sock'),
                                D16_NONCE=spec['nonce'], D16_MODE=spec['mode'])

    def start_command(self, argv, env, **options):
        owned = Command(argv, env, **options)
        self.commands.append(owned)
        self.audit.write('owned-command-start', argv=argv, pid=owned.child.pid)
        return owned

    def command(self, args, timeout=10):
        pin(self.spec['ctl'], self.spec['ctl_sha256'])
        argv = [str(self.spec['ctl']), *args, '--json']
        owned = self.start_command(argv, self.environment, cwd=self.base / 'repo',
                        deadline=min(self.deadline, time.monotonic() + timeout))
        if self.spec.get('mode') == 'output-control':
            while not owned.step():
                driver_live(self, owned.deadline)
            driver_live(self, owned.deadline)
        code, out, err = owned.wait()
        self.audit.write('command', argv=argv, pid=owned.child.pid,
                         code=code, stdout=out.decode(), stderr=err.decode())
        return code, finite_json(out, cap=1024 * 1024)

    def capture_launch(self, args):
        if self.launch_result is None:
            self.launch_result = self.launch.wait()
            code, out, err = self.launch_result
            self.audit.write('launch', argv=args, pid=self.launch.child.pid, code=code,
                             stdout=out.decode(), stderr=err.decode())
        return self.launch_result

    def register(self):
        self.observer = Observer(str(self.spec['observer']), self.spec['observer_sha256'])
        self.audit.write('observer-start', pid=self.observer.child.pid)
        server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        server.bind(str(self.base / 'control.sock'))
        server.listen(1)
        server.settimeout(.05)
        args = [str(self.spec['ctl']), 'run', '--backend', 'claude', '--freedom',
                'unrestricted', '--repo', str(self.base / 'repo'), '--prompt',
                'D16 finite offline custody check', '--json']
        self.launch = self.start_command(args, self.environment, cwd=self.base / 'repo',
                              deadline=min(self.deadline, time.monotonic() + 30))
        self.audit.write('launch-start', argv=args, pid=self.launch.child.pid,
                         environment=self.environment)
        deadline = min(self.deadline, time.monotonic() + 30)
        self.observer.phase_deadline = deadline
        try:
            while time.monotonic() < deadline:
                if self.launch.step():
                    self.capture_launch(args)
                try:
                    self.control, _ = server.accept()
                    break
                except socket.timeout:
                    # Started acknowledges the owner's handoff, not that the fake
                    # has finished interpreter startup and connected to this gate.
                    continue
            if self.control is None:
                raise CustodyError('fake registration deadline')
            self.control.settimeout(1)
            ready = read_record(self.control, deadline)
            expected = (self.spec['nonce'] + ' ready').encode()
            if self.spec['mode'] == 'output-control':
                count = ready[len(expected) + 1:] if ready.startswith(expected + b' ') else b''
                if not count.isdigit() or count.startswith(b'0') or not 0 < int(count) < 16384:
                    raise CustodyError('fake init reply differs')
                self.init_length = int(count)
            elif ready != expected:
                raise CustodyError('fake nonce/gate differs')
            # Reap our dispatcher before sampling the detached owner's metadata:
            # its expected reparenting must not race the identity bookends.
            self.capture_launch(args)
            self.roles = enroll(self.observer, self.control, self.spec['ctl'],
                                self.spec['fake'], self.base / 'state', deadline,
                                self.start_command)
            self.audit.write('registered', roles=self.roles)
            code, out, err = self.capture_launch(args)
            reply = finite_json(out)
            if code or not isinstance(reply.get('result', {}).get('task_id'), str):
                raise CustodyError('launch outcome unreconciled')
            self.task = reply['result']['task_id']
            binding = corroborate(self.base / 'state' / 'store.sqlite3', self.base,
                                  self.task, self.roles['owner']['identity'],
                                  self.roles['fake']['identity'])
            if time.monotonic() >= deadline:
                raise CustodyError('registration completed after deadline')
            self.binding = binding
            self.audit.write('binding', **binding)
        finally:
            server.close()

    def driver_action(self, timeout=90):
        deadline = min(self.deadline, time.monotonic() + timeout)
        if not self.driver.select(max(0, deadline - time.monotonic())):
            return 'deadline'
        try:
            message = read_record(sys.stdin, deadline, cap=128)
        except CustodyError:
            return 'disconnect'
        if message != b'finish':
            return 'abort'
        return 'finish'

    def completion(self, deadline=None, release=True):
        deadline = min(self.deadline, deadline or self.deadline, time.monotonic() + 35)
        if release:
            self.control.sendall(b'release\n')
        while time.monotonic() < deadline:
            if self.driver.select(0):
                raise CustodyError('driver disconnected during completion')
            timeout = (max(.001, deadline - time.monotonic())
                       if self.spec.get('mode') == 'output-control' else 10)
            code, status = self.command(['status', self.task], timeout=timeout)
            if self.spec.get('mode') == 'output-control':
                driver_live(self, deadline)
            if code == 0 and status.get('task', {}).get('status') == 'completed':
                return
            time.sleep(.1)
        raise CustodyError('healthy completion deadline')

    def observe(self, role):
        value = self.observer.observe(role)
        self.audit.write('observation', role=role, value=value)
        return value

    def wait_gone(self, role, seconds):
        deadline = min(self.deadline, getattr(self, 'cleanup_deadline', self.deadline),
                       time.monotonic() + seconds)
        last = 'unknown'
        while time.monotonic() < deadline:
            self.observer.phase_deadline = deadline
            state = self.observe(role)
            if state in GONE:
                return True
            if state not in ('matching', 'unknown'):
                raise CustodyError('unknown cleanup identity')
            last = state
            time.sleep(min(.1, max(0, deadline - time.monotonic())))
        if last == 'unknown':
            raise CustodyError('unknown cleanup identity at deadline')
        return False

    def stop(self, role):
        if self.wait_gone(role, 2):
            return
        for action in ('term', 'kill'):
            if self.cleanup_deadline - time.monotonic() < 15:
                raise CustodyError('insufficient cleanup budget for signal')
            self.observer.phase_deadline = self.cleanup_deadline
            self.audit.write('signal-intention', role=role, action=action)
            answer = self.observer.signal(role, action)
            self.audit.write('signal-result', role=role, action=action, result=answer)
            if self.wait_gone(role, 2):
                return
        raise CustodyError('cleanup identity still live')

    def cleanup(self):
        # Channel abort is separate from product cancellation; no further workload.
        if self.control is not None:
            self.control.close()
            self.control = None
            self.audit.write('fake-control-closed')
        if self.roles is None:
            raise CustodyError('bootstrap registration unresolved; preserve')
        if not self.wait_gone('fake', 10):
            raise CustodyError('fake watchdog exit unobserved')
        self.cleanup_deadline = min(self.deadline, time.monotonic() + 30)
        self.audit.write('external-cleanup-begin', deadline=self.cleanup_deadline)
        if self.spec.get('mode') == 'output-control':
            for role in ('writer', 'owner'):
                if not self.wait_gone(role, 10):
                    raise CustodyError('cooperative cleanup survivor; preserve')
        else:
            self.stop('writer')
            self.stop('owner')
        deadline = min(self.cleanup_deadline, time.monotonic() + 5)
        while True:
            try:
                case_inventory_clear(self.roles, deadline, self.start_command)
                holders_clear(self.base / 'state', deadline, self.start_command)
                break
            except CustodyError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(.1)
        if self.launch is not None:
            self.launch.wait()
        for command in getattr(self, 'commands', []):
            command.wait()
        self.observer.close(timeout=max(0, min(2, self.cleanup_deadline - time.monotonic())))
        self.observer = None
        self.audit.write('settled')

    def run(self):
        result = dict(measurement='unexercised', cleanup='preserved', fault_armed=False)
        try:
            self.register()
            print('D16-GUARDIAN ready', flush=True)
            action = self.driver_action()
            self.audit.write('driver-action', action=action)
            if action == 'finish':
                if self.spec['mode'] == 'output-control':
                    run_control(self)
                else:
                    self.completion()
                result['measurement'] = ('healthy_output_control' if self.spec['mode'] == 'output-control'
                                         else 'healthy_completed')
            else:
                result['measurement'] = 'driver_' + action
        except Exception as exc:
            result['error'] = str(exc)
            self.audit.write('measurement-error', error=str(exc))
        try:
            self.cleanup()
            result['cleanup'] = 'settled'
        except Exception as exc:
            result['cleanup_error'] = str(exc)
            self.audit.write('preserved', error=str(exc))
        if self.observer is not None:
            try:
                limit = getattr(self, 'cleanup_deadline', self.deadline)
                self.observer.close(timeout=max(0, min(2, limit - time.monotonic())))
                self.observer = None
                self.audit.write('observer-closed-after-failure')
            except Exception as exc:
                result['observer_error'] = str(exc)
                result['cleanup'] = 'preserved'
        self.audit.receipt(result)
        self.audit.close()
        self.driver.close()
        print('D16-GUARDIAN final ' + json.dumps(result), flush=True)
        return 0 if result['cleanup'] == 'settled' and 'error' not in result else 1


def main():
    return Guardian(load_spec(Path(sys.argv[1]).resolve(strict=True))).run()


if __name__ == '__main__':
    raise SystemExit(main())
