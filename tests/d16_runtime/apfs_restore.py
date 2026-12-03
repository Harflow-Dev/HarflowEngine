"""No-engine APFS restoration: inert by default, exact digest for selection."""
import argparse
import hashlib
import json
import os
from pathlib import Path
from .apfs_packet import load_packet
from .policy import CustodyError


def execute(packet, *, selected_sha256, packet_bytes, launcher=None):
    """A digest selector is not authorization; caller must hold exact run approval."""
    from .protocol import finite_json
    if finite_json(packet_bytes, cap=65536) != packet:
        raise CustodyError('selected APFS bytes/value differ')
    if hashlib.sha256(packet_bytes).hexdigest() != selected_sha256:
        raise CustodyError('selected APFS packet bytes differ')
    # Runtime and subprocess modules are imported only on explicit execution.
    from .apfs_budget import Budget, Commands
    from .apfs_packet import reserve_case
    from .apfs_supervisor import start, monitor, verify_final, PreservedWorkerError
    from .mounted import _copy_harness
    from .mounted_host import acl_clean
    from .recovery_packet import PYTHON_PINS
    from .case import pin
    base = reserve_case(packet)
    budget = Budget()
    budget.enter('setup')
    env = dict(PATH='/usr/bin:/bin', HOME=str(base / 'home'), TMPDIR=str(base / 'tmp'), LC_ALL='C')
    host = Commands(base, env, budget=budget)
    owned = []
    result = dict(status='preserved', evidence=str(base), no_engine=True, release_qualified=False)
    launch = launcher or start
    try:
        host.journal('selected-packet', exact_byte_sha256=selected_sha256,
                     source_commit=packet['source_commit'], owner_approval=False,
                     same_uid_check_unlink_race=True, no_product_fault=True)
        for name in ('home', 'tmp', 'mount-root'):
            (base / name).mkdir(mode=0o700)
        (base / 'mount-root' / 'payload').mkdir(mode=0o700)
        with (base / 'packet.json').open('xb') as output:
            output.write(packet_bytes)
            output.flush()
            os.fsync(output.fileno())
        _copy_harness(packet, base)
        for name in ('stub', 'executable'):
            pin(PYTHON_PINS[name]['path'], PYTHON_PINS[name]['sha256'])
        for path in (base.parent, base, base / 'mount-root', base / 'mount-root' / 'payload'):
            acl_clean(host, path)
        final = _owned_run(launch, monitor, host, owned, base, 'volume', selected_sha256,
                           budget.overall, {'setup_deadline': budget.phases['setup']})
        report = verify_final(base, 'volume', final)
        if not report.get('descriptors_closed'):
            raise CustodyError('original volume descriptor closure unproved')
        # Only a successful actual wait, complete journal, and consistent final record reach here.
        budget.check(overall_only=True)
        budget.enter('settlement')
        custody = {k: report[k] for k in ('boot', 'pids', 'worker_pid', 'worker_session')}
        if any(child.poll() is None for child in host.children):
            raise CustodyError('controller metadata helper wait unresolved')
        custody['pids'] = sorted(set(custody['pids']) | {child.pid for child in host.children})
        config = dict(settlement_deadline=budget.phases['settlement'], underlying=report['underlying'], mounted=report['mounted'],
                      custody=custody)
        final = _owned_run(launch, monitor, host, owned, base, 'settlement', selected_sha256,
                           budget.overall, config)
        verify_final(base, 'settlement', final)
        for item in PYTHON_PINS.values():
            pin(item['path'], item['sha256'])
        result.update(status='pass', measurement='no_engine_apfs_capacity_restoration', detached=True)
    except Exception as exc:
        if isinstance(exc, PreservedWorkerError):
            result['verified_worker_reason'] = dict(role=exc.role, result=exc.result,
                                                 unresolved_pids=exc.unresolved_pids)
        result['error'] = str(exc)
        host.journal('preserved', error=str(exc), no_automatic_detach=True,
                     owned_pids=[child.pid for child in owned],
                     unresolved_pids=[child.pid for child in owned if child.poll() is None])
    finally:
        host.journal('apfs-result', **result)
        host.close()
    return result


def _owned_run(launch, monitor, host, owned, base, role, digest, overall, config):
    host.budget.check()
    host.journal('worker-intent', role=role, digest=digest, overall=overall,
                 session='new', stdin='DEVNULL', inherited_control=True)
    host.budget.check()
    initial_deadline = host.budget.check()
    child, control = launch(base, role, digest, overall, config, registry=owned,
             on_spawn=lambda child: host.journal('worker-spawn', role=role, pid=child.pid),
             guard=host.budget.check)
    try:
        if role == 'volume':
            host.budget.retire_preparation(host.journal)
    except Exception as exc:
        os.close(control)
        host.journal('worker-wait', role=role, pid=child.pid, actual_wait=None,
                     observed_exit=child.poll(), error=str(exc), no_signal=True,
                     original_handle_retained=True)
        raise
    final = monitor(child, control, role, overall, host.journal, phase_deadline=initial_deadline)
    if final['result'].get('status') == 'preserved':
        from .apfs_supervisor import verify_final
        verify_final(base, role, final)
        raise CustodyError('preserved worker journal unexpectedly returned')
    return final


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--packet', type=Path, required=True)
    parser.add_argument('--execute', metavar='EXACT_PACKET_SHA256')
    args = parser.parse_args(argv)
    packet, data = load_packet(args.packet, args.execute, return_bytes=True)
    if args.execute is None:
        print(json.dumps(dict(status='static_validated', case=packet['case'],
              packet_sha256=hashlib.sha256(data).hexdigest(), effects=False, owner_approval=False)))
        return 0
    result = execute(packet, selected_sha256=args.execute, packet_bytes=data)
    print(json.dumps(result, indent=2))
    return 0 if result['status'] == 'pass' else 1


if __name__ == '__main__':
    raise SystemExit(main())
