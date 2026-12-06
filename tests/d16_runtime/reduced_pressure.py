"""Explicit release-CLI actual-pressure reads and retry (reduced cases 8/9)."""
import argparse
import errno
import json
import os
import stat
import time
from .reduced_host import Host, MIN_FREE, capacity
from .reduced_preflight import (REFUSAL, ctl, environment, positive_control,
                                run_args, settled, validate_inputs)
from .reduced_store_checks import assert_unchanged, snapshot_store

def score_read(command, code, document, task):
    """Admit only exact successful task evidence or the explicit storage refusal set."""
    if command not in ("status", "list") or not isinstance(document, dict):
        raise ValueError("invalid read input")
    error = document.get("error")
    if code == 1 and isinstance(error, dict):
        data = error.get("data")
        if error.get("code") == "state_busy" or (error.get("code") == "state_incompatible" and isinstance(data, dict) and data.get("reason") == "infrastructure_unavailable"):
            return "refused"
    if code != 0 or error is not None:
        raise ValueError("unapproved read outcome")
    if command == "status":
        row = document.get("task")
        if not isinstance(row, dict) or row.get("task_id") != task or row.get("status") != "completed" or type(row.get("exit_code")) is not int or row["exit_code"] != 0:
            raise ValueError("successful status lost confirmed completed task")
    else:
        rows = document.get("tasks")
        if not isinstance(rows, list) or document.get("history_incomplete") is not False or document.get("refused_tasks") != []:
            raise ValueError("successful list is incomplete")
        if not any(isinstance(row, dict) and row.get("task_id") == task
                   and row.get("status") == "completed" and type(row.get("exit_code")) is int
                   and row["exit_code"] == 0 for row in rows):
            raise ValueError("successful list lost confirmed task")
    return "success"


def file_identity(info):
    return dict(device=info.st_dev, inode=info.st_ino, size=info.st_size,
                allocated=info.st_blocks * 512)


def fill_enospc(mount, device, host):
    """Use ordinary allocation with a sticky 1 MiB to 768 KiB switch."""
    deadline = time.monotonic() + 120
    pattern = (b"D16-APFS-RESTORE\x7f" * 65537)[:1024 * 1024]
    fine, witness, total = False, None, 0
    with (mount / "filler").open("xb", buffering=0) as handle:
        for index in range(1500):
            if time.monotonic() >= deadline:
                raise ValueError("pressure allocation deadline exceeded")
            before = os.fstat(handle.fileno())
            if mount.stat().st_dev != device or before.st_dev != device:
                raise ValueError("filler left disposable device")
            available = capacity(mount)
            if not fine and available <= 32 * 1024 * 1024:
                host.record("filler-fine-switch", index=index, available=available, written=total)
            fine = fine or available <= 32 * 1024 * 1024
            requested = 768 * 1024 if fine else 1024 * 1024
            if total + requested > 1024 * 1024 * 1024:
                raise ValueError("filler image-byte allocation bound exceeded")
            try:
                written = handle.write(pattern[:requested])
            except OSError as error:
                if error.errno != errno.ENOSPC:
                    raise
                after = os.fstat(handle.fileno())
                witness = dict(index=index, requested=requested, errno=error.errno,
                               written=total, before=file_identity(before), after=file_identity(after))
                if file_identity(before) != file_identity(after):
                    raise ValueError("terminal filler identity or allocation changed")
                host.record("filler-write-enospc", **witness)
                os.fsync(handle.fileno())
                host.record("filler-flushed", **file_identity(os.fstat(handle.fileno())))
                break
            if written != requested:
                raise ValueError("short filler write without terminal ENOSPC")
            total += written
        if witness is None:
            raise ValueError("no terminal filler ENOSPC within allocation bound")
    witness["closed_available"] = capacity(mount)
    host.record("pressure-closed", **witness)
    return witness


def restore_filler(mount, device, host, witness):
    filler = mount / "filler"
    current = filler.lstat()
    expected = witness["after"]
    if mount.stat().st_dev != device or not stat.S_ISREG(current.st_mode) or any(file_identity(current)[key] != expected[key] for key in ("device", "inode", "size")):
        raise ValueError("owned filler changed; preserve")
    filler.unlink()
    for _ in range(80):
        available = capacity(mount)
        if available >= MIN_FREE:
            host.record("restored-space", available=available, removed=str(filler))
            return available
        time.sleep(0.25)
    raise ValueError("headroom not restored within settlement bound")


def check_reads(host, binary, env, repo, tasks, allow_refusal=False):
    outcomes = {}
    for task in tasks:
        for command, args in (("status", ["status", task, "--json"]), ("list", ["list", "--json"])):
            code, doc = ctl(host, binary, env, args, repo)
            outcome = score_read(command, code, doc, task)
            if outcome == "refused" and not allow_refusal:
                raise ValueError("restored store did not reopen")
            outcomes[f"{command}:{task}"] = outcome
    return outcomes


def confirmed(snapshot, tasks, baseline=None):
    if baseline is not None and (snapshot["generation"] != baseline["generation"] or snapshot["watermark"] < baseline["watermark"]):
        raise ValueError("confirmed generation or watermark regressed")
    rows = snapshot["rows"].get("task_headers", [])
    if any(not any(repr(task) + "," in row for row in rows) for task in tasks):
        raise ValueError("confirmed database row lost")
    if baseline is not None and not set(baseline["rows"].get("task_headers", [])).issubset(rows):
        raise ValueError("confirmed task rows changed")


def retry_case(host, binary, env, root, repo, before, task, witness):
    starts = (host.base / "starts").read_bytes()
    code, doc = ctl(host, binary, env, run_args(repo), repo)
    if code != 1 or doc.get("error", {}).get("code") != "invalid_params" or doc["error"].get("message") != REFUSAL:
        raise ValueError("unexpected pressured run refusal")
    settled(host, root)
    if (host.base / "starts").read_bytes() != starts:
        raise ValueError("pressured refusal started fake task")
    after = snapshot_store(root, host.base / "pressured")
    assert_unchanged(before, after)
    restore_filler(root.parent, witness["after"]["device"], host, witness)
    retry = positive_control(host, binary, env, root, repo)
    if retry == task or (host.base / "starts").read_bytes() != starts + b"start\n":
        raise ValueError("retry did not create exactly one distinct task")
    final = snapshot_store(root, host.base / "retried")
    confirmed(final, [task, retry], before)
    if final["watermark"] <= before["watermark"]:
        raise ValueError("retry did not confirm a later commit")
    check_reads(host, binary, env, repo, [task, retry])
    return dict(refusal_snapshot=after, final_snapshot=final, retry_task=retry)


def execute_case(binary, base, number):
    base.mkdir(mode=0o700)
    host = Host(base)
    mount, node, device = host.attach("1g")
    root = mount / "s"
    root.mkdir(mode=0o700)
    env, repo = environment(base, root), base / "repo"
    try:
        spaces = {name: capacity(path) for name, path in (("root", root), ("repo", repo), ("tmp", base / "tmp"))}
        host.record("healthy-space", **spaces)
        if min(spaces.values()) < MIN_FREE:
            raise ValueError("healthy control lacks headroom")
        task = positive_control(host, binary, env, root, repo)
        check_reads(host, binary, env, repo, [task])
        before = snapshot_store(root, base / "before")
        confirmed(before, [task])
        if (base / "starts").read_bytes() != b"start\n":
            raise ValueError("healthy fake start count differs")
        witness = fill_enospc(mount, device, host)
        if capacity(root) >= MIN_FREE or min(capacity(repo), capacity(base / "tmp")) < MIN_FREE:
            raise ValueError("pressure boundary differs")
        if number == 8:
            results = dict(reads=check_reads(host, binary, env, repo, [task], allow_refusal=True))
            after = snapshot_store(root, base / "pressured")
            assert_unchanged(before, after)
            results["pressured_snapshot"] = after
            restore_filler(mount, device, host, witness)
            check_reads(host, binary, env, repo, [task])
        else:
            results = retry_case(host, binary, env, root, repo, before, task, witness)
        settled(host, root)
        host.detach(mount, node, device)
        receipt = dict(case=number, passed=True, task_id=task, baseline=before, pressure=witness,
                       detached=True, **results)
        (base / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n")
        return receipt
    except Exception as error:
        host.record("preserved", reason=str(error), mount=str(mount), node=node)
        raise


def run_cases(ctl_path, expected_sha256, base, cases=(8, 9)):
    binary, base = validate_inputs(ctl_path, expected_sha256, base)
    if not cases or any(case not in (8, 9) for case in cases) or len(set(cases)) != len(cases):
        raise ValueError("cases must be distinct 8/9")
    base.mkdir(mode=0o700)
    return {case: execute_case(binary, base / str(case), case) for case in cases}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ctl", required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--base", required=True)
    parser.add_argument("--case", choices=("8", "9", "both"), default="both")
    args = parser.parse_args()
    run_cases(args.ctl, args.sha256, args.base, (8, 9) if args.case == "both" else (int(args.case),))


if __name__ == "__main__":
    main()
