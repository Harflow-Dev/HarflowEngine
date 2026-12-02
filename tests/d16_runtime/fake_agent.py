#!/usr/bin/python3 -IS
"""Finite offline fake with independent abort even during blocked stdio."""
import json
import os
import socket
import sys
import threading
import time
import uuid


def _watch(control, deadline, gate, result_gate=None, nonce=None, written=None):
    control.settimeout(0.1)
    data = bytearray()
    stage = 0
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
            if result_gate is None and command == b"release\n" and stage == 0:
                stage = 1
                gate.set()
            elif result_gate is not None and command == (nonce + " output\n").encode() and stage == 0:
                stage = 1
                gate.set()
            elif result_gate is not None and command == (nonce + " result\n").encode() and stage == 1 and written.is_set():
                stage = 2
                result_gate.set()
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
    mode = os.environ.get("D16_MODE", "normal")
    if mode not in ("normal", "disconnect", "output-control"):
        os._exit(74)
    result_gate = threading.Event() if mode == "output-control" else None
    written = threading.Event()
    threading.Thread(target=_watch, args=(control, time.monotonic() + 240, gate,
                                         result_gate, nonce, written), daemon=True).start()
    initial = sys.stdin.buffer.readline(65537)
    if not initial or len(initial) > 65536:
        os._exit(76)
    initial_frame = json.dumps({"type": "system", "subtype": "init", "session_id": session,
                                "tools": [{"name": "Read"}]}) + "\n"
    sys.stdout.buffer.write(initial_frame.encode('utf-8'))
    sys.stdout.buffer.flush()
    ready = nonce + " ready"
    if result_gate is not None:
        ready += " " + str(len(initial_frame.encode('utf-8')))
    control.sendall((ready + "\n").encode("ascii"))
    gate.wait()
    written_bytes = 0
    for index in range(4 if result_gate is not None else 32):
        frame = json.dumps({"type": "assistant", "session_id": session,
                          "message": {"id": (nonce + "-stdout-%d" % index) if result_gate is not None else "d16-%d" % index,
                                      "content": [{"type": "text", "text": "d16 finite output"}]}}) + "\n"
        encoded = frame.encode("utf-8")
        if len(encoded) >= 16384:
            os._exit(76)
        sys.stdout.buffer.write(encoded)
        sys.stdout.buffer.flush()
        written_bytes += len(encoded)
    if result_gate is not None:
        written.set()
        control.sendall((nonce + " output-written " + str(written_bytes) + "\n").encode("ascii"))
        result_gate.wait()
    print(json.dumps({"type": "result", "subtype": "success", "is_error": False,
                      "result": "d16 finite output", "session_id": session}), flush=True)


if __name__ == "__main__":
    main()
