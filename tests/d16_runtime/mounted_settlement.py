"""Conjunctive successful actor settlement before any ordinary detach."""
import hashlib
import json
import os
from pathlib import Path
from .output_capture import snapshot
from .mounted_layout import inventory, layout_checkpoint
from .policy import CustodyError


def _json(base, name):
    return json.loads(snapshot(base, base / name)['data'])


def _pids(value):
    result = set()
    if isinstance(value, dict):
        for key, item in value.items():
            if key in ('pid', 'guardian_pid') and type(item) is int and item > 0:
                result.add(item)
            result.update(_pids(item))
    elif isinstance(value, list):
        for item in value:
            result.update(_pids(item))
    return result


def evidence(host, base, result, layout):
    base = Path(base)
    layout_checkpoint(base, layout)
    receipt, driver = _json(base, 'receipt.json'), _json(base, 'driver.json')
    records = driver.get('records', [])
    if (result.get('status') != 'pass' or result.get('guardian_exit') != 0
            or driver.get('guardian_exit') != 0 or receipt != result.get('receipt')
            or receipt.get('measurement') != 'healthy_output_control'
            or receipt.get('cleanup') != 'settled' or receipt.get('fault_armed') is not False
            or any(k in receipt for k in ('error', 'cleanup_error', 'observer_error'))
            or len(records) != 2 or records[0] != 'D16-GUARDIAN ready'
            or not records[1].startswith('D16-GUARDIAN final ')
            or json.loads(records[1].removeprefix('D16-GUARDIAN final ')) != receipt
            or snapshot(base, base / 'guardian.stderr')['length']):
        raise CustodyError('guardian actual exit/receipt not successful; preserve')
    audit = [json.loads(row) for row in snapshot(base, base / 'custody.jsonl')['data'].splitlines()]
    bindings = [row for row in audit if row.get('event') == 'binding']
    registered = [row for row in audit if row.get('event') == 'registered']
    checkpoints = [row for row in audit if row.get('event') == 'output-checkpoint']
    if (len(bindings) != 1 or len(registered) != 1 or len(checkpoints) != 2
            or [r.get('stage') for r in checkpoints] != ['baseline', 'gated']
            or any(row.get('event') in ('signal-intention', 'signal-result') for row in audit)
            or set(registered[0].get('roles', {})) != {'owner', 'writer', 'fake'}
            or not any(row.get('event') == 'settled' for row in audit)):
        raise CustodyError('incomplete actor audit scope')
    binding = {key: bindings[0][key] for key in ('generation', 'task', 'attempt', 'operation')}
    events = [row.get('event') for row in audit if row.get('event') in
              ('output-checkpoint', 'output-gate', 'pipe-write-reply', 'result-gate')]
    if events != ['output-checkpoint', 'output-gate', 'pipe-write-reply', 'output-checkpoint', 'result-gate']:
        raise CustodyError('actor output gate audit order')
    if any(role['identity']['boot_uuid'].lower() != host.boot.lower()
           for role in registered[0]['roles'].values()):
        raise CustodyError('registered process boot differs')
    inventory(base / 'state' / 'private-payload', binding)
    _copy_raw(host, base, binding, checkpoints)
    return audit, driver, registered[0]['roles']['owner']['identity']['pid']


def _copy_raw(host, base, binding, checkpoints):
    payload = base / 'state' / 'private-payload' / binding['generation'] / binding['task'] / binding['attempt']
    destination = base / 'raw-evidence'
    destination.mkdir(mode=0o700)
    for stream in ('stdout', 'stderr', 'loss'):
        value = snapshot(base, payload / (stream + '.raw'))
        if stream != 'stdout' and value['length']:
            raise CustodyError('nonempty final stderr/loss')
        if stream != 'loss':
            for checkpoint in checkpoints:
                prefix = checkpoint[stream]
                if ((value['device'], value['inode']) != (prefix['device'], prefix['inode'])
                        or prefix['length'] > value['length']
                        or hashlib.sha256(value['data'][:prefix['length']]).hexdigest() != prefix['sha256']):
                    raise CustodyError('final raw audit prefix differs')
        target = destination / (stream + '.raw')
        with target.open('xb') as output:
            output.write(value['data'])
            output.flush()
            os.fsync(output.fileno())
        host.journal('raw-copy', stream=stream, **{k: v for k, v in value.items() if k != 'data'})


def census(host, base, audit, driver, owner):
    boot = host.run(['/usr/sbin/sysctl', '-n', 'kern.bootsessionuuid'], 8)['stdout'].decode().strip()
    if not host.boot or boot.lower() != host.boot.lower():
        raise CustodyError('same boot not corroborated')
    pids = _pids(audit) | _pids(driver) | _pids(host.events) | {child.pid for child in host.children}
    rows = host.run(['/bin/ps', '-axo', 'pid=,ppid=,pgid='], 8)['stdout'].decode().splitlines()
    seen = set()
    if not rows:
        raise CustodyError('empty final census')
    for line in rows:
        fields = line.split()
        if len(fields) != 3 or any(not x.isdigit() for x in fields):
            raise CustodyError('unknown final census')
        pid, parent, group = map(int, fields[:3])
        seen.add(pid)
        if parent == owner or group == owner:
            raise CustodyError('original owner group candidate remains')
    if pids & seen:
        raise CustodyError('recorded PID still present (including possible reuse)')
    host.journal('same-boot-pid-absence', pids=sorted(pids), owner_group=owner,
                 scope='UID 503 visible process metadata; no containment claim')
    for args in (['+D', str(Path(base) / 'state')], ['+f', '--', str(Path(base) / 'state' / 'private-payload')]):
        result = host.run(['/usr/sbin/lsof', '-t', *args], 8, allowed=(1,))
        if result['stdout'] or result['stderr']:
            raise CustodyError('holders visible or unknown')
    host.journal('no-visible-holders', uid=503, system_wide_proof=False)
