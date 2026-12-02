"""Owned child commands with bounded output, wait and no implicit signalling."""
import os
import selectors
import subprocess
import time
from .policy import CustodyError


class Command:
    def __init__(self, argv, env, *, cwd=None, deadline=None, cap=1024 * 1024):
        self.deadline = min(deadline or time.monotonic() + 10, time.monotonic() + 30)
        self.cap = cap
        self.result = None
        self.output = [bytearray(), bytearray()]
        self.child = subprocess.Popen(argv, env=env, cwd=cwd, stdin=subprocess.DEVNULL,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                      close_fds=True, bufsize=0)
        self.selector = selectors.DefaultSelector()
        for index, stream in enumerate((self.child.stdout, self.child.stderr)):
            os.set_blocking(stream.fileno(), False)
            self.selector.register(stream, selectors.EVENT_READ, index)

    def step(self, timeout=0.02):
        if self.result is not None:
            return True
        if time.monotonic() >= self.deadline:
            raise CustodyError("command deadline; owned child preserved")
        for key, _ in self.selector.select(min(timeout, self.deadline - time.monotonic())):
            chunk = os.read(key.fileobj.fileno(), 65536)
            if not chunk:
                self.selector.unregister(key.fileobj)
                key.fileobj.close()
            else:
                self.output[key.data].extend(chunk)
                if sum(map(len, self.output)) > self.cap:
                    raise CustodyError("command output cap; owned child preserved")
        return self.child.poll() is not None and not self.selector.get_map()

    def wait(self):
        if self.result is not None:
            return self.result
        while not self.step():
            pass
        code = self.child.wait(timeout=max(0.001, self.deadline - time.monotonic()))
        self.selector.close()
        self.result = code, bytes(self.output[0]), bytes(self.output[1])
        return self.result
