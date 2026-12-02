"""Private case pins and outside-volume durable custody audit."""
from dataclasses import asdict, is_dataclass
import hashlib
import json
import os
from pathlib import Path
import stat
import time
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


def encode(value):
    if is_dataclass(value):
        return asdict(value)
    if isinstance(value, Path):
        return str(value)
    raise TypeError('unsupported audit value')


class Audit:
    def __init__(self, base):
        self.base = Path(base)
        self.path = self.base / 'custody.jsonl'
        self.stream = self.path.open('x', encoding='utf-8')

    def write(self, event, **value):
        self.stream.write(json.dumps(dict(event=event, at=time.monotonic(), **value),
                                     default=encode) + '\n')
        self.stream.flush()
        os.fsync(self.stream.fileno())

    def receipt(self, value):
        path = self.base / 'receipt.json'
        with path.open('w', encoding='utf-8') as output:
            json.dump(value, output, indent=2, default=encode)
            output.write('\n')
            output.flush()
            os.fsync(output.fileno())

    def close(self):
        self.stream.close()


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
    if 'mounted_layout' in spec:
        from .mounted_layout import layout_checkpoint
        if spec['mode'] != 'output-control':
            raise CustodyError('mounted layout requires output-control')
        layout_checkpoint(base, spec['mounted_layout'])
    return spec
