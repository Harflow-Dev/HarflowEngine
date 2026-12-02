"""Synthetic actors with original child wait custody and finite self-exit."""
import argparse
import json
import os
import signal
import subprocess
import sys
import time
from .policy import CustodyError
from .protocol import finite_json, read_record

WATCHDOG = 73


def frame(nonce, **fields):
    data = json.dumps(dict(nonce=nonce, **fields), separators=(',', ':')).encode()
    if len(data) > 8192:
        raise CustodyError('actor output frame cap')
    if os.write(sys.stdout.fileno(), data + b'\n') != len(data) + 1:
        raise CustodyError('partial actor reply')


def actor_argv(python, nonce, case, role, deadline):
    return [python, '-S', '-P', '-u', '-m', 'tests.d16_runtime.recovery_keeper', '--nonce', nonce,
            '--case', case, '--role', role, '--deadline', str(deadline)]


def read_action(nonce, deadline):
    value = finite_json(read_record(sys.stdin, deadline))
    if set(value) != {'nonce', 'action'} or value['nonce'] != nonce:
        raise CustodyError('actor control differs')
    return value['action']


def leaf(args):
    signal.signal(signal.SIGTERM, signal.SIG_IGN if args.case == 'B' else signal.SIG_DFL)
    frame(args.nonce, event='ready', role=args.role, pid=os.getpid())
    if args.case == 'D' and args.role == 'writer':
        # Independent lifetime; an orphan never treats owner EOF as exit evidence.
        while time.monotonic() < args.deadline:
            time.sleep(min(.2, max(0, args.deadline - time.monotonic())))
        return WATCHDOG
    try:
        return 0 if read_action(args.nonce, args.deadline) == 'finish' else 74
    except CustodyError:
        return WATCHDOG


def send(child, nonce, action):
    data = json.dumps(dict(nonce=nonce, action=action)).encode() + b'\n'
    os.set_blocking(child.stdin.fileno(), False)
    if os.write(child.stdin.fileno(), data) != len(data):
        raise CustodyError('partial actor command')


def actual_wait(child, deadline):
    try:
        return child.wait(timeout=max(.001, deadline - time.monotonic()))
    except subprocess.TimeoutExpired as exc:
        raise CustodyError('original child wait unresolved; preserve') from exc


def bootstrap(args, children):
    roles = ('writer', 'fake', 'extra') if args.case == 'C' else ('writer', 'fake')
    for role in roles:
        argv = actor_argv(sys.executable, args.nonce, args.case, role, args.deadline - 2)
        child = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 stderr=subprocess.DEVNULL, close_fds=True, bufsize=0,
                                 env={'PATH': '/usr/bin:/bin', 'PYTHONPATH': os.getcwd()})
        children[role] = child
        ready = finite_json(read_record(child.stdout, min(args.deadline, time.monotonic() + 5)))
        if ready != dict(nonce=args.nonce, event='ready', role=role, pid=child.pid):
            raise CustodyError('child readiness differs')
    frame(args.nonce, event='ready', role='owner', pid=os.getpid(),
          children={role: child.pid for role, child in children.items()})


def owner_loop(args, children, waits):
    while time.monotonic() < args.deadline:
        action = read_action(args.nonce, args.deadline)
        if action == 'finish-fake':
            send(children['fake'], args.nonce, 'finish')
            waits['fake'] = actual_wait(children['fake'], args.deadline)
        elif action == 'reap-writer':
            waits['writer'] = actual_wait(children['writer'], args.deadline)
        elif action == 'finish-writer':
            send(children['writer'], args.nonce, 'finish')
            waits['writer'] = actual_wait(children['writer'], args.deadline)
        elif action == 'finish':
            for role, child in children.items():
                if role not in waits:
                    send(child, args.nonce, 'finish')
                    waits[role] = actual_wait(child, args.deadline)
            frame(args.nonce, event='waits', action=action, waits=waits)
            return 0, False
        elif action == 'abandon' and args.case == 'D' and waits.get('fake') == 0:
            frame(args.nonce, event='waits', action=action, waits=waits)
            return 0, True
        else:
            raise CustodyError('actor command order')
        frame(args.nonce, event='waits', action=action, waits=waits)
    return WATCHDOG, False


def owner_finally(args, children, waits, orphan=False):
    records, failed = [], False
    # Closing only original control channels requests cooperative bounded exits.
    # A successful D writer is the one intentional independent-lifetime orphan.
    for role, child in children.items():
        record = dict(role=role, pid=child.pid)
        if orphan and role == 'writer':
            record.update(state='intentional-D-orphan', independent_deadline=args.deadline - 2)
        elif role in waits:
            record.update(state='owner-reported-actual-wait', code=waits[role])
        else:
            try:
                if not child.stdin.closed:
                    child.stdin.close()
            except Exception as exc:
                record['control_close_error'] = str(exc)
                failed = True
            try:
                waits[role] = actual_wait(child, args.deadline)
                record.update(state='owner-reported-actual-wait', code=waits[role])
            except Exception as exc:
                record.update(state='unresolved-preserve', error=str(exc))
                failed = True
        records.append(record)
    data = json.dumps(dict(nonce=args.nonce, event='owner-final-custody',
                           records=records, generic_signals=False)).encode() + b'\n'
    if len(data) > 8192:
        raise CustodyError('keeper final custody frame cap')
    descriptor = os.open('keeper-custody.jsonl', os.O_WRONLY | os.O_CREAT | os.O_EXCL,
                         0o600)
    try:
        if os.write(descriptor, data) != len(data):
            raise CustodyError('keeper custody partial write')
        os.fsync(descriptor)
    finally:
        os.close(descriptor)
    if failed:
        raise CustodyError('keeper original child custody unresolved; preserve')


def owner(args):
    signal.signal(signal.SIGTERM, signal.SIG_IGN if args.case == 'B' else signal.SIG_DFL)
    children, waits, orphan = {}, {}, False
    try:
        bootstrap(args, children)
        code, orphan = owner_loop(args, children, waits)
        return code
    finally:
        owner_finally(args, children, waits, orphan)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--nonce', required=True)
    parser.add_argument('--case', choices=list('ABCD'), required=True)
    parser.add_argument('--role', choices=['owner', 'writer', 'fake', 'extra'], required=True)
    parser.add_argument('--deadline', type=float, required=True)
    args = parser.parse_args()
    if (len(args.nonce) != 32 or any(c not in '0123456789abcdef' for c in args.nonce)
            or not 0 < args.deadline - time.monotonic() <= 55):
        raise CustodyError('actor bounds')
    try:
        return owner(args) if args.role == 'owner' else leaf(args)
    except (CustodyError, OSError):
        return WATCHDOG


if __name__ == '__main__':
    raise SystemExit(main())
