"""Shared private spec and exact executable pin predicates."""
import hashlib
import json
import os
from pathlib import Path
import stat
from .policy import CustodyError


def pin(path, digest):
    path = Path(path)
    if (not path.is_absolute() or path.resolve() != path
            or any(c.isspace() for c in str(path))
            or not stat.S_ISREG(path.lstat().st_mode)
            or not os.access(path, os.X_OK)
            or hashlib.sha256(path.read_bytes()).hexdigest() != digest):
        raise CustodyError('executable path/digest pin differs')
    return path


def load_spec(path):
    path = Path(path)
    if path.resolve() != path or path.is_symlink() or path.stat().st_size > 16384:
        raise CustodyError('spec path/size')
    base = path.parent
    for target in (path, base):
        info = target.stat()
        if info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise CustodyError('case permissions')
    spec = json.loads(path.read_text())
    if spec['nonce'] != (base / '.d16-case').read_text() or len(spec['nonce']) != 32:
        raise CustodyError('case marker differs')
    if spec.get('mode') not in ('normal', 'disconnect', 'output-control'):
        raise CustodyError('case mode')
    spec['base'] = base
    spec['ctl'] = pin(spec['ctl'], spec['ctl_sha256'])
    spec['observer'] = pin(spec['observer'], spec['observer_sha256'])
    spec['fake'] = pin(base / 'bin' / 'claude', spec['fake_sha256'])
    return spec


def load_healthy_spec(path):
    spec = load_spec(path)
    if spec['mode'] != 'output-control' or 'mounted_layout' in spec:
        raise CustodyError('healthy output-control nonmounted layout required')
    return spec
