"""Bounded runner for the vendored lifecycle conformance harness.

The harness runs in its own session so that a timeout or interrupt can signal the whole
process group. Processes that escaped the group are found by the run's temporary root in
their command line and stopped; anything without that root in its argv is never signalled.
"""

import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

TESTS = Path(__file__).resolve().parent
PROVENANCE = TESTS / "conformance-provenance.json"
MANIFEST = TESTS / "conformance-contracts" / "14f0c1fe" / "contracts" / "v1" / "manifest.json"



MAX_ROOT_BYTES = 40  # enforced on macOS, where the observer socket limit is tight
HARNESS_TIMEOUT = 900
TERM_GRACE = 10
SURVIVOR_GRACE = 5
TAIL_CHARS = 4000
CASE_NAMES = (
    "refusals", "complete", "nonzero", "detached-resume",
    "cancel", "owner-death", "pre-state-run", "task-list-watch",
)


def temp_parent(platform=None):
    """/private/tmp on macOS (short, symlink-free); the default temp directory elsewhere."""
    return "/private/tmp" if (platform or sys.platform) == "darwin" else tempfile.gettempdir()


def product_version():
    return json.loads(PROVENANCE.read_text(encoding="utf-8"))["product_version"]


def make_temp_root():
    """A short root keeps the observer's socket paths under the platform limit."""
    return tempfile.mkdtemp(prefix="hfp30.", dir=temp_parent())


def harness_command(python, engine_bin, engine_sha256, version, manifest, manifest_sha256, output):
    return [
        python, "-B", "-m", "conformance.lifecycle",
        "--engine-bin", str(engine_bin), "--engine-sha256", engine_sha256,
        "--seam", "path-fake", "--product-version", version,
        "--manifest", str(manifest), "--manifest-sha256", manifest_sha256,
        "--output", str(output), "--invocation-id", uuid.uuid4().hex,
    ]


def harness_environment(base, temp_root):
    environment = {
        key: value for key, value in base.items()
        if key not in ("HARFLOW_STATE_ROOT", "HARFLOW_TASK_ID", "HARFLOW_DEPTH", "HARFLOW_ROOT_TASK_ID")
    }
    scratch = Path(temp_root) / "tmp"
    scratch.mkdir(exist_ok=True)
    environment["TMPDIR"] = str(scratch)
    environment["PYTHONDONTWRITEBYTECODE"] = "1"
    environment["PYTHONPYCACHEPREFIX"] = str(Path(temp_root) / "pycache")
    return environment


def _signal_group(process, sig, errors):
    try:
        os.killpg(process.pid, sig)
    except ProcessLookupError:
        pass
    except OSError as error:
        errors.append(f"group signal {int(sig)} to {process.pid}: {error}")


def _tail(data):
    text = data.decode("utf-8", "replace") if isinstance(data, bytes) else (data or "")
    return text[-TAIL_CHARS:]


def mentions_root(command, root):
    """True when `root` appears as a whole path prefix: a sibling like `<root>-x` never matches."""
    pattern = r"(?:^|(?<=[\s='\":]))" + re.escape(root) + r"(?=$|[/\s'\"])"
    return re.search(pattern, command) is not None


def find_survivors(temp_root):
    """(pid, command) of other processes whose command line holds the temp root. May raise."""
    listing = subprocess.run(
        ["ps", "-axww", "-o", "pid=,command="], capture_output=True, text=True, check=True, timeout=20
    ).stdout
    found = []
    for line in listing.splitlines():
        pid_text, _, command = line.strip().partition(" ")
        if not pid_text.isdigit() or int(pid_text) == os.getpid() or not mentions_root(command, temp_root):
            continue
        found.append((int(pid_text), command.strip()))
    return found


def _alive(pid, errors=None):
    """False only when the pid is observed gone or a zombie; an unclear observation counts as alive."""
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    try:
        done = subprocess.run(
            ["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True, timeout=20
        )
    except (OSError, subprocess.SubprocessError) as error:
        if errors is not None:
            errors.append(f"liveness of {pid} unknown: {error}")
        return True
    state = done.stdout.strip()
    if done.returncode == 0 and state:
        return not state.startswith("Z")
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        pass
    if errors is not None:
        errors.append(f"liveness of {pid} unknown: ps exit {done.returncode}, output {state!r}")
    return True


def _send(pid, sig, errors):
    try:
        os.kill(pid, sig)
    except ProcessLookupError:
        pass
    except OSError as error:
        errors.append(f"signal {int(sig)} to {pid}: {error}")


def reap_survivors(temp_root, grace=SURVIVOR_GRACE):
    """SIGTERM, then SIGKILL after `grace` seconds, only to pids whose command is unchanged.

    Returns {"found", "errors", "still_alive"}; a scan failure is reported, never raised.
    """
    report = {"found": [], "errors": [], "still_alive": []}
    try:
        found = find_survivors(temp_root)
    except (OSError, subprocess.SubprocessError) as error:
        report["errors"].append(f"survivor scan failed: {error}")
        return report
    report["found"] = found
    for pid, _ in found:
        _send(pid, signal.SIGTERM, report["errors"])
    deadline = time.monotonic() + grace
    pending = [pid for pid, _ in found]
    while pending and time.monotonic() < deadline:
        pending = [pid for pid in pending if _alive(pid, report["errors"])]
        if pending:
            time.sleep(0.1)
    if pending:
        try:
            current = set(find_survivors(temp_root))
        except (OSError, subprocess.SubprocessError) as error:
            report["errors"].append(f"survivor rescan failed, no SIGKILL sent: {error}")
            current = set()
        for pid, command in found:
            if pid in pending and (pid, command) in current:
                _send(pid, signal.SIGKILL, report["errors"])
        time.sleep(0.2)
        report["still_alive"] = [pid for pid in pending if _alive(pid, report["errors"])]
    return report


def run_bounded(command, cwd, env, temp_root, timeout=HARNESS_TIMEOUT,
                term_grace=TERM_GRACE, survivor_grace=SURVIVOR_GRACE):
    """Run `command` in a new session; returns a result dict, never raising on timeout."""
    process = subprocess.Popen(
        command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
    )
    abnormal = None
    group_errors = []
    try:
        stdout, stderr = process.communicate(timeout=timeout)
    except (subprocess.TimeoutExpired, KeyboardInterrupt) as error:
        abnormal = "timeout" if isinstance(error, subprocess.TimeoutExpired) else "interrupt"
        _signal_group(process, signal.SIGTERM, group_errors)
        try:
            process.wait(timeout=term_grace)
        except subprocess.TimeoutExpired:
            pass
        _signal_group(process, signal.SIGKILL, group_errors)
        reaped = reap_survivors(temp_root, survivor_grace)
        try:
            stdout, stderr = process.communicate(timeout=term_grace)
        except subprocess.TimeoutExpired as late:
            stdout, stderr = late.output, late.stderr
    if not abnormal:
        reaped = (reap_survivors(temp_root, survivor_grace) if process.returncode != 0
                  else {"found": [], "errors": [], "still_alive": []})
    result = {
        "returncode": process.returncode, "abnormal": abnormal, "survivors": reaped["found"],
        "survivor_errors": group_errors + reaped["errors"], "still_alive": reaped["still_alive"],
        "stdout_tail": _tail(stdout), "stderr_tail": _tail(stderr),
    }
    if abnormal == "interrupt":
        raise KeyboardInterrupt(describe(result, temp_root))
    return result


def describe(result, temp_root):
    lines = [
        f"exit={result['returncode']} abnormal={result['abnormal']} temp_root={temp_root}",
        f"survivors: {result['survivors']}",
        f"survivor errors: {result['survivor_errors']}; still alive: {result['still_alive']}",
        "--- stdout tail ---", result["stdout_tail"],
        "--- stderr tail ---", result["stderr_tail"],
    ]
    return "\n".join(lines)
