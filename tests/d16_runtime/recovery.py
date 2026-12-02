"""Inert validation by default; exact digest required for separately approved run."""
import argparse
import hashlib
import json
import os
import time
from .recovery_packet import load_packet, reserve_case


def main():
    deadline = time.monotonic() + 240
    parser = argparse.ArgumentParser()
    parser.add_argument('packet')
    parser.add_argument('--execute-sha256')
    args = parser.parse_args()
    packet, selected = load_packet(args.packet, args.execute_sha256, return_bytes=True)
    if args.execute_sha256 is None:
        print(json.dumps(dict(validated=True, executed=False,
                    packet_sha256=hashlib.sha256(selected).hexdigest())))
        return 0
    from .recovery_host import run_case
    base = reserve_case(packet)
    with (base / 'selected-packet.json').open('xb') as output:
        output.write(selected)
        output.flush()
        os.fsync(output.fileno())
    with (base / 'execute-selector.txt').open('x') as output:
        output.write(args.execute_sha256 + '\n')
        output.flush()
        os.fsync(output.fileno())
    for case in packet['cases']:
        run_case(packet, base, case, deadline)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
