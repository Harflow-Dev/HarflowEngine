"""Private case pins and outside-volume durable custody audit."""
from dataclasses import asdict, is_dataclass
import hashlib
import json
import os
from pathlib import Path
import stat
import time
from .policy import CustodyError
from .held_case_spec import pin, load_spec as _load_spec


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
    spec = _load_spec(path)
    if 'mounted_layout' in spec:
        from .mounted_layout import layout_checkpoint
        if spec['mode'] != 'output-control':
            raise CustodyError('mounted layout requires output-control')
        layout_checkpoint(spec['base'], spec['mounted_layout'])
    return spec
