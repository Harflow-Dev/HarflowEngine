"""Explicit healthy mounted control; static validation has no runtime effects."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
from .case import pin
from .driver import prepare_reserved, run
from .mounted_commands import HostCommands
from .mounted_host import acl_clean, attest, create_mount, detach, inspect_acl
from .mounted_layout import initialized_state, inventory, layout_checkpoint
from .mounted_packet import _pins, identity, load_packet, private_directory, reserve_case
from .mounted_settlement import census, evidence
from .policy import CustodyError


def _copy_pins(packet, base, spec):
    directory = base / 'pins'
    directory.mkdir(mode=0o700)
    value = json.loads(spec.read_text())
    for name in ('ctl', 'observer', 'initializer'):
        item = packet['pins'][name]
        source = pin(item['path'], item['sha256'])
        target = directory / name
        shutil.copyfile(source, target)
        target.chmod(0o700)
        pin(target, item['sha256'])
        if name in ('ctl', 'observer'):
            value[name] = str(target)
    if value['fake_sha256'] != packet['pins']['fake']['sha256']:
        raise CustodyError('copied fake differs')
    pin(base / 'bin' / 'claude', value['fake_sha256'])
    spec.write_text(json.dumps(value, indent=2) + '\n')
    return value


def _initialize(host, packet, base):
    root = base / 'state'
    if root.exists() or root.is_symlink():
        raise CustodyError('initializer root already exists')
    argv = [str(base / 'pins' / 'initializer'), 'initialize_empty', '--root', str(root)]
    result = host.run(argv, 30, stdin=b'{}')
    if result['stdout'] != b'null\n':
        raise CustodyError('initializer response differs')
    value = initialized_state(base)
    result = host.run(['/usr/sbin/lsof', '-t', '+D', str(root)], 8, allowed=(1,))
    if result['stdout'] or result['stderr']:
        raise CustodyError('initializer holders visible or unknown')
    payload = root / 'private-payload'
    if payload.exists() or payload.is_symlink():
        raise CustodyError('payload must be absent before owned creation')
    payload.mkdir(mode=0o700)
    private_directory(payload)
    host.journal('initialized-state', **value, payload_underlying=identity(payload),
                 durability='fixture FsyncOnly watermark; not product durability',
                 pairing='retained initializer/release ctl/precreated payload unexercised together')
    return value


def _copy_harness(packet, base):
    parent = base / 'harness'
    parent.mkdir(mode=0o700)
    target = parent / 'd16_runtime'
    target.mkdir(mode=0o700)
    for name, digest in packet['source_manifest'].items():
        data = Path(__file__).with_name(name).read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise CustodyError('harness source changed during copy')
        path = target / name
        with path.open('xb') as output:
            output.write(data)
        path.chmod(0o600)
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise CustodyError('private harness copy differs')
    return parent


def execute(packet, host=None, actor=None, *, selected_sha256=None, packet_bytes=None):
    """Effects only after caller selected the exact immutable packet digest."""
    preflight = []
    def acl_check(path):
        preflight.extend(inspect_acl(path))
    base = reserve_case(packet, acl_check=acl_check)
    env = dict(PATH='/usr/bin:/bin', HOME=str(base / 'home'), TMPDIR=str(base / 'tmp'), LC_ALL='C')
    host = host or HostCommands(base, env)
    result = dict(status='preserved', evidence=str(base), fault_armed=False)
    try:
        host.journal('selected-packet', exact_byte_sha256=selected_sha256, owner_approval=False)
        host.journal('parent-acl-before-reservation', commands=preflight)
        acl_clean(host, base)
        pins = packet['pins']
        _, spec = prepare_reserved(base, pins['ctl']['path'], pins['ctl']['sha256'],
                                  pins['observer']['path'], pins['observer']['sha256'],
                                  packet['subject_source_commit'], 'output-control',
                                  metadata=('mounted-commands.jsonl',))
        _copy_pins(packet, base, spec)
        harness = _copy_harness(packet, base)
        if packet_bytes is not None:
            if hashlib.sha256(packet_bytes).hexdigest() != selected_sha256:
                raise CustodyError('selected packet changed before archive')
            with (base / 'packet.json').open('xb') as output:
                output.write(packet_bytes)
                output.flush()
                os.fsync(output.fileno())
        _prepare(host, packet, base)
        state = _initialize(host, packet, base)
        underlying, mounted = create_mount(host, base)
        layout = dict(version=1, root=state['root'], database=list(state['database_identity']),
                      payload=mounted['payload'])
        value = json.loads(spec.read_text())
        value['mounted_layout'] = layout
        spec.write_text(json.dumps(value, indent=2) + '\n')
        layout_checkpoint(base, layout)
        acl_clean(host, base / 'state' / 'private-payload')
        _pins(packet)
        host.journal('actor-intent', mode='output-control', layout=layout, fault=False)
        observed = actor(base, spec, 'output-control') if actor else run(
            base, spec, 'output-control', journal=host.journal, interpreter=packet['python']['path'],
            harness_path=harness)
        _pins(packet)
        attest(host, base, mounted)
        audit, driver, owner = evidence(host, base, observed, layout)
        host.journal('final-inventory', **inventory(base / 'state' / 'private-payload',
                     next(row for row in audit if row.get('event') == 'binding')))
        census(host, base, audit, driver, owner)
        detach(host, base, underlying, mounted)
        result.update(status='pass', measurement='healthy_mounted_output_control', detached=True)
    except Exception as exc:
        result['error'] = str(exc)
        try:
            host.journal('preserved', error=str(exc), automatic_detach=False)
        except Exception as audit_exc:
            result['audit_error'] = str(audit_exc)
    finally:
        try:
            host.journal('mounted-result', **result)
        except Exception as exc:
            result.update(status='preserved', audit_error=str(exc))
        finally:
            try:
                host.close()
            except Exception as exc:
                result.update(status='preserved', close_error=str(exc))
    return result


def _prepare(host, packet, base):
    host.journal('packet', packet=packet, wrapper_pid=os.getpid(), no_fill=True,
                 qualification='healthy control only; no ENOSPC or signal qualification')
    for path in (Path(packet['parent']['path']), base):
        acl_clean(host, path)
    if private_directory(packet['parent']['path']) != {k: packet['parent'][k] for k in ('device', 'inode')}:
        raise CustodyError('parent identity changed')
    boot = host.run(['/usr/sbin/sysctl', '-n', 'kern.bootsessionuuid'], 8)['stdout'].decode().strip()
    if not re.fullmatch('[0-9A-Fa-f-]{36}', boot):
        raise CustodyError('boot identity unknown')
    host.boot = boot
    host.journal('boot', boot=boot)
    for name in ('ctl', 'observer', 'initializer'):
        pin(base / 'pins' / name, packet['pins'][name]['sha256'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--packet', type=Path, required=True)
    parser.add_argument('--execute', metavar='EXACT_PACKET_SHA256')
    args = parser.parse_args()
    packet, packet_bytes = load_packet(args.packet, args.execute, return_bytes=True)
    if args.execute is None:
        print(json.dumps(dict(status='static_validated', case=packet['case'],
              packet_sha256=hashlib.sha256(packet_bytes).hexdigest(),
              effects=False, owner_approval=False)))
        return 0
    result = execute(packet, selected_sha256=args.execute, packet_bytes=packet_bytes)
    print(json.dumps(result, indent=2))
    return 0 if result['status'] == 'pass' else 1


if __name__ == '__main__':
    raise SystemExit(main())
