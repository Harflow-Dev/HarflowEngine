"""Explicit macOS arm64 release-CLI cases 1/2; importing this module has no effects."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import time
from pathlib import Path
from .reduced_host import Host, MIN_FREE, capacity, fill_below
from .reduced_store_checks import assert_unchanged, snapshot_store

REFUSAL = "Standalone launch admission refused or incomplete."
FAKE = Path(__file__).resolve().parents[2] / "crates/hf-host/src/task_runtime/tests/fake_claude.py"


def environment(base, root):
    for name in ("home", "tmp", "bin", "gates", "repo"):
        (base / name).mkdir(mode=0o700)
    shutil.copyfile(FAKE, base / "bin/claude")
    (base / "bin/claude").chmod(0o700)
    return dict(HOME=str(base / "home"), TMPDIR=str(base / "tmp"),
                PATH=f"{base / 'bin'}:/usr/bin:/bin", HARFLOW_STATE_ROOT=str(root),
                FAKE_STEPS="read,init,text,result,eofwait,exit:0", FAKE_VERSION="2.1.322",
                FAKE_GATES=str(base / "gates"), FAKE_LOG=str(base / "starts"),
                FAKE_PIDFILE=str(base / "fake.pid"), FAKE_OUTLOG=str(base / "fake.out"),
                FAKE_ERRLOG=str(base / "fake.err"))


def ctl(host, binary, env, args, repo):
    code, raw, err = host.command([binary, *args], env=env, cwd=repo)
    document = json.loads(raw)
    host.record("ctl", args=args, code=code, document=document, stderr=err.decode(errors="replace"))
    return code, document


def run_args(repo):
    return ["run", "--backend", "claude", "--freedom", "unrestricted", "--repo", str(repo),
            "--prompt", "Run the scripted task.", "--json"]


def process_sample(host, root):
    result = subprocess.run(["/bin/ps", "-axww", "-o", "pid=,ppid=,command="],
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    if result.returncode != 0 or result.stderr:
        raise ValueError("process census failed; preserve fixture")
    rows = []
    for line in result.stdout.decode("utf-8", errors="strict").splitlines():
        fields = line.split(None, 2)
        if len(fields) < 2 or not fields[0].isdigit() or not fields[1].isdigit():
            raise ValueError("malformed process census; preserve fixture")
        pid, parent = int(fields[0]), int(fields[1])
        if pid <= 0 or parent < 0 or any(row[0] == pid for row in rows):
            raise ValueError("invalid process census identity; preserve fixture")
        rows.append((pid, parent, fields[2] if len(fields) == 3 else ""))
    if not rows:
        raise ValueError("empty process census; preserve fixture")
    owners = {pid for pid, _, argv in rows
              if "__task-owner" in argv.split() and argv.endswith(" " + str(root))}
    host.recorded.update(owners)
    for _ in range(8):
        host.recorded.update(pid for pid, parent, _ in rows if parent in host.recorded)
    associated = [row for row in rows if row[0] in host.recorded]
    host.record("process-census", root=str(root), associated=associated,
                recorded=sorted(host.recorded))
    return associated


def settled(host, root):
    """Require root owners and every observed child PID absent, without signalling."""
    for _ in range(80):
        if not process_sample(host, root):
            return
        time.sleep(0.25)
    raise ValueError("root owner remains; preserve mounted fixture")


def positive_control(host, binary, env, root, repo):
    code, doc = ctl(host, binary, env, run_args(repo), repo)
    if code != 0 or not doc.get("result", {}).get("task_id"):
        raise ValueError("healthy release control did not start")
    task = doc["result"]["task_id"]
    for _ in range(120):
        process_sample(host, root)
        code, doc = ctl(host, binary, env, ["status", task, "--json"], repo)
        if code == 0 and doc.get("task", {}).get("status") == "completed":
            settled(host, root)
            return task
        time.sleep(0.25)
    raise ValueError("healthy control did not complete; preserve")


def reopen(host, binary, env, repo, task):
    for args in (["status", task, "--json"], ["list", "--json"]):
        code, doc = ctl(host, binary, env, args, repo)
        if code != 0 or "error" in doc:
            raise ValueError("release store reopen refused")
        if args[0] == "status" and doc.get("task", {}).get("status") != "completed":
            raise ValueError("confirmed completed task did not survive")


def execute_case(binary, base, number):
    base.mkdir(mode=0o700)
    host = Host(base)
    mount, node, device = host.attach("1g" if number == 1 else "64m")
    root = mount / "s" if number == 1 else base / "s"
    root.mkdir(mode=0o700)
    env = environment(base, root)
    repo = base / "repo"
    try:
        host.record("healthy-space", root=capacity(root), repo=capacity(repo), tmp=capacity(base / "tmp"))
        if min(capacity(root), capacity(repo), capacity(base / "tmp")) < MIN_FREE:
            raise ValueError("healthy control lacks 256 MiB headroom")
        task = positive_control(host, binary, env, root, repo)
        before = snapshot_store(root, base / "before")
        if task not in " ".join(before["rows"].get("task_headers", [])):
            raise ValueError("confirmed task absent from independent database")
        starts = (base / "starts").read_bytes()
        if starts != b"start\n":
            raise ValueError("healthy fake start evidence differs")
        if number == 1:
            fill_below(mount, device, host)
        else:
            repo = mount / "repo"
            repo.mkdir(mode=0o700)
        spaces = {name: capacity(path) for name, path in
                  (("root", root), ("repo", repo), ("tmp", base / "tmp"))}
        host.record("pre-refusal-space", **spaces)
        if spaces["root" if number == 1 else "repo"] >= MIN_FREE:
            raise ValueError("selected boundary is not below 256 MiB")
        selected = "root" if number == 1 else "repo"
        if any(value < MIN_FREE for name, value in spaces.items() if name != selected):
            raise ValueError("nonselected path also lacks headroom")
        code, doc = ctl(host, binary, env, run_args(repo), repo)
        error = doc.get("error", {})
        if code != 1 or error.get("code") != "invalid_params" or error.get("message") != REFUSAL:
            raise ValueError("unexpected refusal exit/code/message")
        settled(host, root)
        if (base / "starts").read_bytes() != starts:
            raise ValueError("refused run started fake task")
        after = snapshot_store(root, base / "after")
        assert_unchanged(before, after)
        if number == 1:
            filler = mount / "filler"
            if mount.stat().st_dev != device or filler.lstat().st_dev != device or not filler.is_file() or filler.is_symlink():
                raise ValueError("owned filler device or type changed; preserve")
            filler.unlink()
            restored = capacity(root)
            host.record("restored-space", root=restored, removed=str(filler))
            if restored < MIN_FREE:
                raise ValueError("root headroom not restored; preserve")
        reopen(host, binary, env, repo, task)
        settled(host, root)
        host.detach(mount, node, device)
        receipt = dict(case=number, passed=True, task_id=task, spaces=spaces,
                       before=before, after=after, detached=True)
        (base / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n")
        return receipt
    except Exception as error:
        host.record("preserved", reason=str(error), mount=str(mount), node=node)
        raise


def validate_inputs(ctl_path, expected_sha256, base):
    binary, base = Path(ctl_path), Path(base)
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise ValueError("macOS arm64 required")
    if not binary.is_absolute() or binary.resolve() != binary or not os.access(binary, os.X_OK):
        raise ValueError("absolute canonical executable required")
    if hashlib.sha256(binary.read_bytes()).hexdigest() != expected_sha256:
        raise ValueError("release ctl digest differs")
    if not base.is_absolute() or base.resolve() != base or len(str(base)) > 60 or base.exists():
        raise ValueError("fresh short absolute canonical host fixture required")
    return binary, base


def run_cases(ctl_path, expected_sha256, base, cases=(1, 2)):
    binary, base = validate_inputs(ctl_path, expected_sha256, base)
    if not cases or any(case not in (1, 2) for case in cases) or len(set(cases)) != len(cases):
        raise ValueError("cases must be distinct 1/2")
    base.mkdir(mode=0o700)
    return {case: execute_case(binary, base / str(case), case) for case in cases}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ctl", required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--base", required=True)
    parser.add_argument("--case", choices=("1", "2", "both"), default="both")
    args = parser.parse_args()
    run_cases(args.ctl, args.sha256, args.base, (1, 2) if args.case == "both" else (int(args.case),))


if __name__ == "__main__":
    main()
