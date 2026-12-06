"""Small bounded host operations for explicitly invoked disposable APFS cases."""
import json
import os
import plistlib
import subprocess
import time
from pathlib import Path

MIN_FREE = 256 * 1024 * 1024


def capacity(path):
    value = os.statvfs(path)
    return value.f_bavail * value.f_frsize


class Host:
    def __init__(self, base):
        self.base = Path(base)
        self.counter = 0
        self.recorded = set()

    def record(self, event, **fields):
        with (self.base / "journal.jsonl").open("a", encoding="utf-8") as handle:
            handle.write(json.dumps(dict(event=event, monotonic=time.monotonic(), **fields)) + "\n")
            handle.flush()
            os.fsync(handle.fileno())

    def command(self, argv, *, env=None, cwd=None, timeout=30):
        self.counter += 1
        prefix = self.base / f"command-{self.counter:04d}"
        self.record("command", argv=[str(v) for v in argv], capture=str(prefix))
        with prefix.with_suffix(".out").open("xb") as out, prefix.with_suffix(".err").open("xb") as err:
            child = subprocess.Popen([str(v) for v in argv], env=env, cwd=cwd,
                                     stdin=subprocess.DEVNULL, stdout=out, stderr=err)
            self.record("started", pid=child.pid)
            try:
                code = child.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                self.record("unsettled", pid=child.pid)
                raise RuntimeError("child unsettled; preserve fixture without detach") from None
        stdout, stderr = prefix.with_suffix(".out").read_bytes(), prefix.with_suffix(".err").read_bytes()
        self.record("wait", pid=child.pid, returncode=code)
        return code, stdout, stderr

    def checked(self, argv, **kwargs):
        result = self.command(argv, **kwargs)
        if result[0] != 0:
            raise ValueError(f"command refused: {argv}: {result}")
        return result[1]

    def attach(self, size):
        image, mount = self.base / "case.dmg", self.base / "m"
        mount.mkdir(mode=0o700)
        self.checked(["/usr/bin/hdiutil", "create", "-size", size, "-fs", "APFS", "-type", "UDIF", image], timeout=90)
        raw = self.checked(["/usr/bin/hdiutil", "attach", "-nobrowse", "-noautoopen", "-plist",
                            "-mountpoint", mount, image], timeout=60)
        entities = plistlib.loads(raw)["system-entities"]
        matching = [v for v in entities if v.get("mount-point") == str(mount)]
        if len(matching) != 1 or mount.stat().st_dev == self.base.stat().st_dev:
            raise ValueError("fresh fixture is not a separate mounted device; preserve")
        self.record("attached", mount=str(mount), device=mount.stat().st_dev, entity=matching[0])
        return mount, matching[0]["dev-entry"], mount.stat().st_dev

    def detach(self, mount, node, device):
        if mount.stat().st_dev != device or device == self.base.stat().st_dev:
            raise ValueError("mount device changed; preserve")
        self.checked(["/usr/bin/hdiutil", "detach", node], timeout=60)
        if mount.stat().st_dev != self.base.stat().st_dev:
            raise ValueError("detach did not restore host mount directory")
        result = subprocess.run(["/usr/bin/hdiutil", "info", "-plist"],
                                stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
        if result.returncode != 0 or result.stderr:
            raise ValueError("image absence query failed")
        images = plistlib.loads(result.stdout).get("images")
        if not isinstance(images, list) or any(not isinstance(image, dict) for image in images):
            raise ValueError("cannot verify image absence after detach")
        if any(image.get("image-path") == str(self.base / "case.dmg") for image in images):
            raise ValueError("fresh image remains attached after detach")
        self.record("detached", node=node, image_absent=str(self.base / "case.dmg"))


def fill_below(mount, device, host):
    """Allocate ordinary non-sparse bytes; stop before ENOSPC is necessary."""
    block = b"D16-REDUCED-FILL\n" * 65536
    deadline = time.monotonic() + 90
    with (mount / "filler").open("xb", buffering=0) as handle:
        for _ in range(1100):
            if mount.stat().st_dev != device or os.fstat(handle.fileno()).st_dev != device:
                raise ValueError("filler left disposable device")
            available = capacity(mount)
            if available < MIN_FREE:
                os.fsync(handle.fileno())
                host.record("pressure", available=capacity(mount), allocated=os.fstat(handle.fileno()).st_blocks * 512)
                return
            if time.monotonic() >= deadline or handle.write(block) != len(block):
                raise ValueError("filler bound or short write")
    raise ValueError("filler allocation bound exceeded")
