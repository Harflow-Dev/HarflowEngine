#!/usr/bin/python3 -IS
import os
from pathlib import Path
import signal
import socket
import sys

directory = Path(__file__).resolve().parent
mode = "probe" if sys.argv[1:] == ["--version"] else "run"
(directory / (mode + ".env")).write_text("\n".join(sorted(os.environ)))
(directory / (mode + ".args")).write_bytes(b"\0".join(map(os.fsencode, sys.argv[1:])))
if mode == "probe":
    sys.stdout.buffer.write((directory / "version").read_bytes())
    sys.stderr.buffer.write((directory / "warning").read_bytes())
    sys.exit(0)

(directory / "stdin").write_bytes(sys.stdin.buffer.read())
steps = (directory / "steps").read_text()
if steps == "kill":
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
sys.stdout.buffer.write((directory / "transcript").read_bytes())
sys.stdout.flush()
if steps in ("term", "kill"):
    with socket.socket(socket.AF_UNIX) as gate:
        gate.connect(str(directory.parent / "g" / "a"))
        gate.recv(1)
        signal.pause()
sys.exit(int(steps))
