"""Explicit release-CLI recovery copy-headroom refusal (reduced case 7)."""
import argparse
import hashlib
import json
import os
import shutil
import sqlite3
import stat
from contextlib import closing
from pathlib import Path
from .reduced_host import Host, MIN_FREE, capacity, fill_below
from .reduced_preflight import (ctl, environment, positive_control, settled,
                                validate_inputs)
from .reduced_pressure import check_reads
from .reduced_store_checks import assert_unchanged, snapshot_store

FLOOR = 32 * 1024 * 1024


def score_refusal(code, document, root):
    """Require the public pre-progress ambiguous-owner refusal, without inference."""
    if type(code) is not int or code != 1 or not isinstance(document, dict) or any(key in document for key in ("result", "progress")):
        raise ValueError("unexpected recovery outcome")
    error = document.get("error")
    data = error.get("data") if isinstance(error, dict) else None
    if (not isinstance(data, dict) or error.get("code") != "state_busy"
            or data.get("reason") != "ambiguous_owner"
            or data.get("state_root") != str(root)
            or data.get("recovery_supported") is not True
            or any(key in data for key in ("operation_id", "backup_id", "backup_path", "phase", "progress"))):
        raise ValueError("recovery did not refuse before progress")


def tree(root, hash_files=True):
    """Record regular bytes and directory identity without following symlinks."""
    result = {}
    for path in [root, *sorted(root.rglob("*"))]:
        info = path.lstat()
        if not (stat.S_ISREG(info.st_mode) or stat.S_ISDIR(info.st_mode)):
            raise ValueError("fixture tree contains a nonregular entry")
        result[str(path.relative_to(root))] = [info.st_dev, info.st_ino, info.st_mode,
            info.st_size if stat.S_ISREG(info.st_mode) else None,
            hashlib.sha256(path.read_bytes()).hexdigest() if hash_files and stat.S_ISREG(info.st_mode) else None]
    return result


def host_snapshot(root, destination, *, immutable_main_only=False):
    before = tree(root)
    value = snapshot_store(root, destination, immutable_main_only=immutable_main_only)
    if tree(root) != before:
        raise ValueError("snapshot changed original names or bytes")
    return value


def prepare(root, host, baseline):
    with closing(sqlite3.connect(root / "store.sqlite3")) as connection:
        checkpoint = connection.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()
        if checkpoint != (0, 0, 0):
            raise ValueError("TRUNCATE checkpoint did not settle")
    for name in ("store.sqlite3-wal", "store.sqlite3-shm"):
        path = root / name
        if path.exists() or path.is_symlink():
            info = path.lstat()
            if not stat.S_ISREG(info.st_mode) or (name.endswith("-wal") and info.st_size != 0):
                raise ValueError("checkpoint sidecar is not regular and empty WAL")
            path.unlink()
    assert_unchanged(baseline, host_snapshot(root, host.base / "prepared", immutable_main_only=True))
    host.record("checkpoint-prepared", checkpoint=checkpoint, wal_absent=True)


def proposal(host, binary, env, repo, root):
    code, doc = ctl(host, binary, env, ["state-inspect", "--json"], repo)
    inspection = doc.get("result", doc)
    offer = inspection.get("recovery", {})
    operation, token = offer.get("operation_id"), offer.get("confirmation_token")
    if (code != 0 or inspection.get("state_root") != str(root)
            or not isinstance(operation, str) or not operation
            or not isinstance(token, str) or not token
            or offer.get("backup_path") != f"{root}.harflow-backup-{operation}"):
        raise ValueError("missing exact-root recovery proposal")
    return offer


def recover(host, binary, env, repo, offer):
    return ctl(host, binary, env, ["state-recover", "--operation-id", offer["operation_id"],
        "--confirmation-token", offer["confirmation_token"], "--json"], repo)


def control(host, binary, env, repo, root, baseline, device):
    clone = root.parent / "control"
    shutil.copytree(root, clone)
    if clone.stat().st_dev != device:
        raise ValueError("control clone left disposable image")
    clone_identity = tree(clone)
    control_env = dict(env, HARFLOW_STATE_ROOT=str(clone))
    offer = proposal(host, binary, control_env, repo, clone)
    if tree(clone) != clone_identity or (clone / "store.sqlite3-wal").exists():
        raise ValueError("control proposal changed prepared clone")
    if capacity(clone) < (clone / "store.sqlite3").stat().st_size + MIN_FREE:
        raise ValueError("control lacks copy headroom")
    code, doc = recover(host, binary, control_env, repo, offer)
    result = doc.get("result", {})
    if code != 0 or result.get("phase") != "completed" or result.get("state_root") != str(clone):
        raise ValueError("healthy recovery control did not complete")
    backup = Path(offer["backup_path"])
    manifest = json.loads((backup / "manifest.json").read_text())
    if (manifest.get("phase") != "completed"
            or manifest.get("owner_evidence", {}).get("basis") != "earlier_snapshot"):
        raise ValueError("control lacks earlier-snapshot completion evidence")
    assert_unchanged(baseline, host_snapshot(backup / "data", host.base / "archived", immutable_main_only=True))
    host.record("recovery-control", clone_identity=clone_identity, result=result, manifest=manifest)
    return result


def headroom(root):
    size = (root / "store.sqlite3").stat().st_size
    available = capacity(root.parent)
    if not FLOOR <= available < size + MIN_FREE:
        raise ValueError("recovery copy-headroom guard not isolated")
    return dict(main_size=size, parent_available=available, guard=size + MIN_FREE)


def execute_case(binary, base):
    base.mkdir(mode=0o700)
    host = Host(base)
    mount, node, device = host.attach("1g")
    root = mount / "s"
    root.mkdir(mode=0o700)
    env, repo = environment(base, root), base / "repo"
    try:
        if min(capacity(root), capacity(repo), capacity(base / "tmp")) < MIN_FREE:
            raise ValueError("healthy seed lacks headroom")
        task = positive_control(host, binary, env, root, repo)
        check_reads(host, binary, env, repo, [task])
        baseline = host_snapshot(root, base / "baseline")
        if (base / "starts").read_bytes() != b"start\n":
            raise ValueError("seed did not start exactly one fake")
        prepare(root, host, baseline)
        control_result = control(host, binary, env, repo, root, baseline, device)
        prepared = tree(root)
        offer = proposal(host, binary, env, repo, root)
        if tree(root) != prepared:
            raise ValueError("treatment proposal changed original store")
        fill_below(mount, device, host)
        inventory = tree(mount, hash_files=False)
        before = headroom(root)
        code, doc = recover(host, binary, env, repo, offer)
        after = headroom(root)
        score_refusal(code, doc, root)
        if tree(mount, hash_files=False) != inventory or tree(root) != prepared:
            raise ValueError("refusal changed tree or retained recovery artifacts")
        assert_unchanged(baseline, host_snapshot(root, base / "refused", immutable_main_only=True))
        filler = mount / "filler"
        info = filler.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_dev != device:
            raise ValueError("owned filler changed; preserve")
        filler.unlink()
        if capacity(root) < MIN_FREE:
            raise ValueError("headroom not restored")
        with (root / "store.sqlite3-wal").open("xb"):
            pass
        check_reads(host, binary, env, repo, [task])
        settled(host, root)
        assert_unchanged(baseline, host_snapshot(root, base / "reopened"))
        host.detach(mount, node, device)
        receipt = dict(case=7, passed=True, task_id=task, baseline=baseline,
            control=control_result, before=before, after=after, refusal=doc, detached=True)
        (base / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n")
        return receipt
    except Exception as error:
        host.record("preserved", reason=str(error), mount=str(mount), node=node)
        raise


def run_case(ctl_path, expected_sha256, base):
    binary, base = validate_inputs(ctl_path, expected_sha256, base)
    return execute_case(binary, base)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ctl", required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--base", required=True)
    args = parser.parse_args()
    run_case(args.ctl, args.sha256, args.base)


if __name__ == "__main__":
    main()
