#!/usr/bin/python3 -IS
"""Finite offline fake with independent abort even during blocked stdio."""
import json
import os
import socket
import sys
import threading
import time
import uuid


def _watch(control, deadline, gate):
    control.settimeout(0.1)
    data = bytearray()
    while time.monotonic() < deadline:
        try:
            chunk = control.recv(1)
        except socket.timeout:
            continue
        except OSError:
            os._exit(74)
        if not chunk:
            os._exit(74)
        data.extend(chunk)
        if len(data) > 128:
            os._exit(74)
        if chunk == b"\n":
            command = bytes(data)
            data.clear()
            if command == b"release\n" and not gate.is_set():
                gate.set()
            else:
                os._exit(74)
    os._exit(75)


def main():
    if "--version" in sys.argv[1:]:
        print("2.1.322 (Claude Code)")
        return
    address = os.environ["D16_CONTROL_SOCKET"]
    nonce = os.environ["D16_NONCE"]
    index = sys.argv.index("--session-id")
    session = str(uuid.UUID(sys.argv[index + 1]))
    control = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    control.settimeout(2)
    control.connect(address)
    gate = threading.Event()
    threading.Thread(target=_watch, args=(control, time.monotonic() + 240, gate), daemon=True).start()
    initial = sys.stdin.buffer.readline(65537)
    if not initial or len(initial) > 65536:
        os._exit(76)
    print(json.dumps({"type": "system", "subtype": "init", "session_id": session,
                      "tools": [{"name": "Read"}]}), flush=True)
    control.sendall((nonce + " ready\n").encode("ascii"))
    gate.wait()
    for index in range(32):
        print(json.dumps({"type": "assistant", "session_id": session,
                          "message": {"id": "d16-%d" % index,
                                      "content": [{"type": "text", "text": "d16 finite output"}]}}), flush=True)
    print(json.dumps({"type": "result", "subtype": "success", "is_error": False,
                      "result": "d16 finite output", "session_id": session}), flush=True)


if __name__ == "__main__":
    main()
