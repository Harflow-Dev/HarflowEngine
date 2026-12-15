"""Bounded, read-only diagnostics for the isolated concurrent-run fixture."""

import calendar
import datetime
import json
import os
import re
import sqlite3
import stat
import subprocess
import time
from pathlib import Path

ROW_LIMIT = 64
PS_LIMIT = 1024 * 1024
CENSUS_PS_LIMIT = 4 * 1024 * 1024
TEXT_LIMIT = 12000
NAME = re.compile(r"[A-Za-z0-9_-]{1,64}\Z")
PROCESS = re.compile(r"(\d{1,10}):(\d{1,12}):(\d{1,6}):[A-Za-z0-9-]{1,64}\Z")
CAUSE_VALUES = {
    "phase": {"start", "tick", "settle_writer"},
    "kind": {"refused", "environment_bounds", "not_started", "poisoned", "storage", "io"},
    "source": {"-", "raw_capture_prepare", "claim", "ready_flush", "service", "finish",
               "owner_lost", "owner_lost_buffered", "ack_send", "partial_frame", "poisoned",
               "uncertain_commit"},
}
STARTUP_STEPS = {
    "writer_attach", "writer_ready", "intent_upload", "raw_ready", "backend_preparation",
    "child_spawn", "not_started", "spawn_publication", "initial_input", "started_reply",
}
SQL = """
SELECT l.task,l.attempt,l.operation,l.generation,l.revision,
       a.state,o.phase,o.revision,o.owner,o.owner_process,o.child,
       CASE WHEN f.id IS NULL THEN 0 ELSE 1 END,
       f.status,f.exit_code,f.output_drained,
       CASE WHEN x.task IS NULL THEN 0 ELSE 1 END
FROM lifecycle_records l
LEFT JOIN launch_attempts a ON a.name=l.task AND a.generation=l.generation
LEFT JOIN ownership_records o ON o.operation=l.operation AND o.attempt=l.attempt
                              AND o.generation=l.generation
LEFT JOIN task_facts f ON f.id=l.task
LEFT JOIN lifecycle_acceptance x ON x.task=l.task
ORDER BY l.task LIMIT ?
"""
BASELINE_SQL = """
SELECT task FROM lifecycle_records
UNION SELECT name FROM launch_attempts
ORDER BY 1 LIMIT ?
"""


def read_rows(root, sql, limit):
    """One bounded SQLite read transaction; never open or create a missing store."""
    uri = (Path(root) / "store.sqlite3").as_uri() + "?mode=ro"
    deadline = time.monotonic() + 0.4
    connection = sqlite3.connect(uri, uri=True, timeout=0.15)
    try:
        connection.execute("PRAGMA query_only=ON")
        connection.set_progress_handler(lambda: int(time.monotonic() >= deadline), 1000)
        connection.execute("BEGIN")
        rows = connection.execute(sql, (limit + 1,)).fetchall()
        return rows[:limit], len(rows) > limit
    finally:
        connection.close()


def baseline(root):
    """None denotes unavailable or truncated evidence."""
    try:
        rows, truncated = read_rows(root, BASELINE_SQL, ROW_LIMIT)
        return None if truncated else {row[0] for row in rows}
    except (OSError, ValueError, sqlite3.Error):
        return None


def stage(state, phase, facts, owner, owner_process, child, accepted):
    if state == "not_started":
        return "not_started"
    if state == "reserved" and phase == 0 and not any((facts, owner, owner_process, child, accepted)):
        return "T0"
    if state == "claimed" and phase == 1 and owner and owner_process and not any((facts, child, accepted)):
        return "T1"
    if state == "spawned" and isinstance(phase, int) and phase >= 2 and facts and owner and owner_process and child:
        return "T2_or_later"
    return "unclassified"


def ps_listing(root, executable, *, timeout=5, limit=CENSUS_PS_LIMIT):
    """Match the complete flattened ps command, including spaced paths.

    ps does not preserve argv boundaries. The canonical executable, role and unique
    fixture root must match the complete display, with a PID/command recheck
    immediately before signalling. No process environment is inspected.
    """
    if not executable or not os.path.isabs(executable) or not os.path.isabs(root):
        raise ValueError("fixture identity unavailable")
    expected_text = f"{executable} __task-owner {root}"
    result = subprocess.run(
        ["/bin/ps", "-axww", "-o", "pid=,command="], capture_output=True,
        encoding="utf-8", check=True, timeout=timeout,
    )
    if not result.stdout or not result.stdout.strip() or len(result.stdout) > limit:
        raise ValueError("ps listing unavailable or truncated")
    found = []
    parsed = False
    for line in result.stdout.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2:
            continue
        pid, command = parts
        if not pid.isdigit():
            continue
        parsed = True
        if command == expected_text:
            found.append((int(pid), command))
    if not parsed:
        raise ValueError("ps listing unavailable")
    if len(found) > ROW_LIMIT:
        raise ValueError("owner listing truncated")
    return found


def ps_starts(pids):
    if not pids:
        return {}
    try:
        result = subprocess.run(
            ["/bin/ps", "-p", ",".join(map(str, pids)), "-o", "pid=,lstart="], capture_output=True,
            encoding="utf-8", check=True, timeout=2, env={"LC_ALL": "C", "TZ": "UTC"},
        )
        starts = {}
        for line in result.stdout[:8192].splitlines():
            pid, value = line.strip().split(None, 1)
            starts[int(pid)] = calendar.timegm(
                datetime.datetime.strptime(value[:64], "%a %b %d %H:%M:%S %Y").timetuple())
        return starts
    except (OSError, ValueError, subprocess.SubprocessError):
        return {}


def process_identity(raw):
    match = PROCESS.fullmatch(raw or "")
    return (int(match[1]), int(match[2])) if match else None


def association(pid, start, raw):
    identity = process_identity(raw)
    if not identity or identity[0] != pid:
        return None
    if start is None:
        return "pid_only"
    return "pid_and_start_second" if start == identity[1] else None


def retained_cause(root, generation, task, attempt):
    if not all(isinstance(value, str) and NAME.fullmatch(value)
               for value in (generation, task, attempt)):
        return "unavailable"
    path = Path(root) / "private-payload" / generation / task / attempt / "owner-retained.cause"
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as handle:
            if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
                return "unavailable"
            data = handle.read(513)
        if len(data) > 512:
            return "unrecognized"
        lines = data.decode("ascii").splitlines()
        if lines == ["harflow-owner: retained cause not recorded"]:
            return "none recorded"
        version = lines[0] if lines else ""
        expected = {"phase", "kind", "errno", "source"}
        if version == "harflow-owner-retained-cause v2":
            expected.add("startup_step")
        if (version in {"harflow-owner-retained-cause v1", "harflow-owner-retained-cause v2"}
                and len(lines) == len(expected) + 2 and lines[-1] == "end"):
            values = dict(line.split(": ", 1) for line in lines[1:-1])
            if (set(values) == expected
                    and all(values[key] in allowed for key, allowed in CAUSE_VALUES.items())
                    and re.fullmatch(r"-|-?\d{1,10}", values["errno"])
                    and ("startup_step" not in expected
                         or (values["phase"] == "start" and values["startup_step"] in STARTUP_STEPS))):
                return values
        return "unrecognized"
    except FileNotFoundError:
        return "none recorded"
    except (OSError, UnicodeError, ValueError):
        return "unavailable"


def snapshot(root, prior, started, children, executable):
    """Return a bounded point-in-time summary without command output or payloads."""
    evidence = {"point_in_time": True,
                "running_cli_pids": [p.pid for p in children if p.poll() is None]}
    try:
        rows, truncated = read_rows(root, SQL, ROW_LIMIT)
        evidence["rows_truncated"] = truncated
    except (OSError, ValueError, sqlite3.Error):
        rows = []
        evidence["store"] = "unavailable"
    try:
        pids = [pid for pid, _ in ps_listing(root, executable, timeout=2, limit=PS_LIMIT)]
        starts = ps_starts(pids)
        owners = [(pid, starts.get(pid)) for pid in pids]
    except (OSError, ValueError, subprocess.SubprocessError):
        owners = []
        evidence["owners"] = "unavailable"
    records = []
    for row in rows:
        (task, attempt, operation, generation, revision, state, phase, owner_revision,
         owner, owner_process, child, facts, status, exit_code, drained, accepted) = row
        cohort = ("unknown" if prior is None else "started" if task in started else
                  "baseline" if task in prior else "new_unattributed")
        records.append({
            "task": task, "attempt": attempt, "operation": operation, "generation": generation,
            "cohort": cohort, "launch": state, "phase": phase,
            "stage": stage(state, phase, facts, owner, owner_process, child, accepted), "revision": revision,
            "owner_revision": owner_revision, "owner": owner,
            "owner_process": owner_process, "child": child, "acceptance": bool(accepted),
            "status": status, "exit": exit_code, "drained": drained,
            "cause": retained_cause(root, generation, task, attempt),
        })
    evidence["records"] = records
    if "owners" not in evidence:
        evidence["owners"] = [
            {"pid": pid, "start_second": start,
             "claims": [{"task": record["task"], "match": match}
                        for record in records
                        if (match := association(pid, start, record["owner_process"]))],
             "claim_status": ("matched" if any(association(pid, start, r["owner_process"]) for r in records)
                              else "no_matching_durable_owner_claim_in_snapshot")}
            for pid, start in owners
        ]
    return evidence


def format_evidence(evidence):
    """Keep complete JSON records within the output budget, with truncation explicit."""
    result = dict(evidence)
    records = result.pop("records", [])
    result["records"] = []
    result["output_truncated"] = False
    while (len(json.dumps(result, separators=(",", ":"))) > TEXT_LIMIT
           and isinstance(result.get("owners"), list) and result["owners"]):
        result["owners"] = result["owners"][:-1]
        result["output_truncated"] = True
    ordered = sorted(records, key=lambda row: row["cohort"] == "baseline")
    for record in ordered:
        result["records"].append(record)
        if len(json.dumps(result, separators=(",", ":"))) > TEXT_LIMIT:
            result["records"].pop()
            result["output_truncated"] = True
            break
    return "concurrent fixture snapshot " + json.dumps(result, separators=(",", ":"))
