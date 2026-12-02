"""Healthy D16 custody driver. Deliberately contains no disk-image/fill operations."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import selectors
import shutil
import subprocess
import sys
import tempfile
import time
from .case import pin
from .policy import CustodyError
from .protocol import read_record


def await_guardian(child, deadline):
    """Disconnect and retain the real child handle through bounded cleanup."""
    if not child.stdin.closed:
        try:
            child.stdin.close()
        except BrokenPipeError:
            pass
    retained = 0
    with selectors.DefaultSelector() as selector:
        selector.register(child.stdout, selectors.EVENT_READ)
        while child.poll() is None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise CustodyError('guardian wait unresolved; preserve')
            for key, _ in selector.select(min(.1, remaining)):
                data = os.read(key.fileobj.fileno(), 65536)
                if not data:
                    selector.unregister(key.fileobj)
                retained += len(data)
    code = child.wait(timeout=max(.001, deadline - time.monotonic()))
    if retained > 1024 * 1024:
        raise CustodyError('guardian output overflow during failure cleanup')
    return code


def prepare(parent, ctl, ctl_sha256, observer, observer_sha256, subject_commit, mode="normal"):
    if mode not in ('normal', 'disconnect', 'output-control'):
        raise CustodyError('case mode')
    parent = Path(parent)
    if (not parent.is_absolute() or parent.resolve() != parent or not parent.is_dir()
            or parent.stat().st_uid != os.getuid() or parent.stat().st_mode & 0o077):
        raise CustodyError('private canonical evidence parent required')
    ctl, observer = pin(ctl, ctl_sha256), pin(observer, observer_sha256)
    if len(os.fsencode(parent / ('d16-custody-' + 'x' * 8) / 'control.sock')) > 100:
        raise CustodyError('use a shorter private evidence parent for the Unix socket')
    if not re.fullmatch('[0-9a-f]{40}', subject_commit):
        raise CustodyError('full subject source revision required')
    base = Path(tempfile.mkdtemp(prefix='d16-custody-', dir=parent))
    os.chmod(base, 0o700)
    return prepare_reserved(base, ctl, ctl_sha256, observer, observer_sha256,
                            subject_commit, mode)


def prepare_reserved(base, ctl, ctl_sha256, observer, observer_sha256, subject_commit,
                     mode='output-control', *, metadata=()):
    """Populate an already exclusively reserved empty private case."""
    base = Path(base)
    if (base.resolve(strict=True) != base or base.is_symlink() or not base.is_dir()
            or base.stat().st_uid != os.getuid() or base.stat().st_mode & 0o077
            or {p.name for p in base.iterdir()} != set(metadata)
            or mode not in ('normal', 'disconnect', 'output-control')):
        raise CustodyError('reserved case must be empty and private')
    ctl, observer = pin(ctl, ctl_sha256), pin(observer, observer_sha256)
    if len(os.fsencode(base / 'control.sock')) > 100:
        raise CustodyError('use a shorter private evidence parent for the Unix socket')
    for name in ('bin', 'home', 'tmp', 'repo'):
        (base / name).mkdir(mode=0o700)
    source = Path(__file__).with_name('fake_agent.py').resolve(strict=True)
    target = base / 'bin' / 'claude'
    shutil.copyfile(source, target)
    target.chmod(0o700)
    nonce = secrets.token_hex(16)
    (base / '.d16-case').write_text(nonce)
    spec = dict(mode=mode, nonce=nonce, ctl=str(ctl), ctl_sha256=ctl_sha256,
                observer=str(observer), observer_sha256=observer_sha256,
                subject_source_commit=subject_commit,
                fake_sha256=hashlib.sha256(target.read_bytes()).hexdigest(),
                custody_source_sha256={p.name: hashlib.sha256(p.read_bytes()).hexdigest()
                                       for p in sorted(source.parent.glob('*.py'))})
    path = base / 'spec.json'
    path.write_text(json.dumps(spec, indent=2) + '\n')
    path.chmod(0o600)
    return base, path


def run(base, spec, mode, *, journal=None, interpreter=None, harness_path=None):
    if json.loads(Path(spec).read_text()).get('mode') != mode:
        raise CustodyError('driver/spec mode differs')
    tests = Path(harness_path) if harness_path else Path(__file__).resolve().parents[1]
    environment = dict(PATH='/usr/bin:/bin', PYTHONPATH=str(tests),
                       PYTHONDONTWRITEBYTECODE='1')
    executable = interpreter or sys.executable
    argv = [executable, '-S', *(['-P'] if harness_path else []), '-m', 'd16_runtime.guardian', str(spec)]
    cwd = base if harness_path else None
    err = (base / 'guardian.stderr').open('xb')
    child = None
    deadline = time.monotonic() + 305
    records = []
    try:
        if journal:
            journal('guardian-intent', argv=argv, cwd=str(cwd) if cwd else None,
                    environment=environment)
        child = subprocess.Popen(argv,
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err,
                                 env=environment, close_fds=True, start_new_session=True,
                                 bufsize=0, cwd=cwd)
        if journal:
            journal('guardian-spawn', pid=child.pid)
        ready = read_record(child.stdout, min(deadline, time.monotonic() + 40))
        records.append(ready.decode())
        if ready != b'D16-GUARDIAN ready':
            raise CustodyError('guardian did not reach registration barrier')
        if mode in ('normal', 'output-control'):
            child.stdin.write(b'finish\n')
            child.stdin.flush()
        else:
            child.stdin.close()
        final = read_record(child.stdout, deadline)
        records.append(final.decode())
        if not final.startswith(b'D16-GUARDIAN final '):
            raise CustodyError('guardian final framing')
        code = child.wait(timeout=max(.001, deadline - time.monotonic()))
        if journal:
            journal('guardian-wait', pid=child.pid, actual_exit=code)
        receipt = json.loads((base / 'receipt.json').read_text())
        expected = {'normal': 'healthy_completed', 'output-control': 'healthy_output_control',
                    'disconnect': 'driver_disconnect'}[mode]
        if (code or receipt.get('cleanup') != 'settled'
                or receipt.get('measurement') != expected or receipt.get('fault_armed') is not False):
            raise CustodyError('custody qualification failed; inspect receipt')
        return dict(case=mode, status='pass', guardian_pid=child.pid,
                    guardian_exit=code, evidence=str(base), receipt=receipt)
    finally:
        try:
            if child is not None and child.poll() is None:
                await_guardian(child, deadline)
            elif child is not None and not child.stdin.closed:
                child.stdin.close()
        finally:
            try:
                (base / 'driver.json').write_text(json.dumps(dict(mode=mode,
                            guardian_pid=child.pid if child is not None else None,
                            guardian_exit=child.poll() if child is not None else None,
                            records=records), indent=2) + '\n')
            finally:
                err.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('ctl', 'observer', 'evidence'):
        parser.add_argument('--' + name, type=Path, required=True)
    for name in ('ctl-sha256', 'observer-sha256', 'subject-source-commit'):
        parser.add_argument('--' + name, required=True)
    parser.add_argument('--mode', choices=('normal', 'disconnect', 'output-control'), required=True)
    args = parser.parse_args()
    base, spec = prepare(args.evidence, args.ctl, args.ctl_sha256,
                         args.observer, args.observer_sha256, args.subject_source_commit, args.mode)
    try:
        result = run(base, spec, args.mode)
    except Exception as exc:
        result = dict(case=args.mode, status='preserved', evidence=str(base), error=str(exc))
    print(json.dumps(result, indent=2))
    return 0 if result['status'] == 'pass' else 1


if __name__ == '__main__':
    raise SystemExit(main())
