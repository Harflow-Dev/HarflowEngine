"""Owns the actual ignored-test helper handle and its bounded output."""
import hashlib
import os
import subprocess
import time
from .policy import CustodyError, Identity
from .protocol import read_record


class ExactRefusal:
    """Only the complete bare observer policy-refusal frame."""


class Observer:
    def __init__(self, executable, sha256, *, lifetime=300):
        if not os.path.isabs(executable) or not 0 < lifetime <= 300:
            raise CustodyError("observer bounds")
        with open(executable, "rb") as source:
            actual = hashlib.file_digest(source, "sha256").hexdigest()
        if actual != sha256:
            raise CustodyError("observer pin")
        self.deadline = time.monotonic() + lifetime
        self.phase_deadline = self.deadline
        self.output_bytes = 0
        self.requests = 0
        self.pending_helpers = set()
        self.child = subprocess.Popen(
            [executable, "--exact", "d16_observer_server", "--ignored", "--nocapture", "--test-threads=1"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            close_fds=True, env={"PATH": "/usr/bin:/bin", "RUST_TEST_NOCAPTURE": "1"},
            bufsize=0)

    def request(self, command, timeout=2, *, exact_refusal=False):
        if getattr(self, "output_accounting_uncertain", False):
            raise CustodyError("helper output accounting uncertain; preserve")
        if (not isinstance(command, str) or not command.isascii()
                or any(ord(c) < 32 for c in command) or len(command) > 8191
                or self.requests >= 512
                or self.output_bytes >= getattr(self, "output_cap", 1024 * 1024)
                or time.monotonic() >= min(self.deadline, self.phase_deadline)):
            raise CustodyError("observer request bounds")
        self.requests += 1
        # Input is below pipe capacity; a failed/late write preserves the helper.
        os.set_blocking(self.child.stdin.fileno(), False)
        data = (command + "\n").encode("ascii")
        try:
            if os.write(self.child.stdin.fileno(), data) != len(data):
                raise CustodyError("partial helper request")
        except OSError as exc:
            raise CustodyError("helper request unavailable") from exc
        deadline = min(self.deadline, self.phase_deadline, time.monotonic() + timeout)
        while True:
            remaining = getattr(self, "output_cap", 1024 * 1024) - self.output_bytes
            if remaining <= 0:
                raise CustodyError("helper total output cap")
            try:
                record = read_record(self.child.stdout, deadline, cap=min(8192, remaining - 1))
            except Exception as exc:
                if hasattr(self, "output_cap"):
                    self.output_accounting_uncertain = True
                    raise CustodyError("helper raw read failed; output accounting uncertain; preserve: "
                                       + str(exc)[:2048]) from exc
                raise
            self.output_bytes += len(record) + 1
            if self.output_bytes > getattr(self, "output_cap", 1024 * 1024):
                raise CustodyError("helper total output cap")
            # libtest may prefix its current test name on the first protocol line.
            marker = record.find(b"D16/1 ")
            if marker < 0:
                continue
            prefix = record[:marker]
            if prefix and prefix != b"test d16_observer_server ... ":
                raise CustodyError("ambiguous protocol framing")
            response = record[marker + 6:].decode("ascii")
            if response.startswith("refused"):
                if exact_refusal and response == "refused" and not prefix:
                    return ExactRefusal()
                fields = response.split()
                if len(fields) == 3 and fields[1] == "pending-helper" and fields[2].isdigit():
                    self.pending_helpers.add(int(fields[2]))
                raise CustodyError("helper " + response)
            return response

    def sample(self, pid):
        fields = self.request(f"sample {pid}").split()
        if len(fields) != 10 or fields[0] != "sample":
            raise CustodyError("sample framing")
        return {"identity": Identity(int(fields[1]), int(fields[2]), int(fields[3]), fields[4]),
                "ppid": int(fields[5]), "pgid": int(fields[6]), "session": int(fields[7]),
                "zombie": fields[8] == "1", "path": bytes.fromhex(fields[9]).decode()}

    def register(self, role, identity, path):
        return self.request(f"register {role} {identity.pid} {identity.start_seconds} "
                            f"{identity.start_microseconds} {identity.boot_uuid} {os.fsencode(path).hex()}")

    def seal(self):
        return self.request("seal", timeout=10)

    def observe(self, role):
        return self.request(f"observe {role}").removeprefix("observation ").lower()

    def signal(self, role, action):
        return self.request(f"signal {role} {action}", timeout=15)

    def close(self, timeout=2):
        self.child.stdin.close()
        try:
            result = self.child.wait(timeout=timeout)
        except subprocess.TimeoutExpired as exc:
            raise CustodyError(f"helper wait unresolved; preserve; pending={sorted(self.pending_helpers)}") from exc
        if result:
            if getattr(self, "output_accounting_uncertain", False):
                raise CustodyError("helper failed; raw read accounting uncertain; preserve")
            tail = bytearray()
            os.set_blocking(self.child.stdout.fileno(), False)
            for _ in range(16):
                cap = getattr(self, "output_cap", None)
                remaining = 4096 if cap is None else min(4096, cap - self.output_bytes)
                if remaining <= 0:
                    break
                try:
                    chunk = os.read(self.child.stdout.fileno(), remaining)
                except BlockingIOError:
                    break
                if not chunk:
                    break
                tail.extend(chunk)
                if cap is not None:
                    self.output_bytes += len(chunk)
            raise CustodyError("helper failed; preserve; " + tail.decode("ascii", errors="replace"))
        self.child.stdout.close()
        return result
