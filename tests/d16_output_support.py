"""Shared private doubles for focused D16 output-control tests."""
import hashlib
import json
import sqlite3
import socket
import tempfile
import threading
import time
import unittest
from contextlib import closing
from pathlib import Path
from unittest import mock

from d16_runtime import driver, fake_agent, output_capture, output_control
from d16_runtime.case import Audit, load_spec
from d16_runtime.policy import CustodyError, Identity

class _ReadyDriver:
    def __init__(self, events=()):
        self.events = list(events)

    def select(self, _timeout):
        return bool(self.events.pop(0)) if self.events else False


class _Audit:
    def __init__(self):
        self.records = []

    def write(self, event, **values):
        self.records.append((event, values))


class _Guardian:
    def __init__(self, events=()):
        self.deadline = time.monotonic() + 300
        self.base = Path("/scratch/d16-case")
        self.driver = _ReadyDriver(events)
        self.control = mock.Mock()
        self.audit = _Audit()
        self.observer = mock.Mock()
        self.binding = {"generation": "a" * 32, "operation": "b" * 32}
        self.roles = {}
        self.init_length = 0
        self.spec = {"nonce": "c" * 32}
        self.completion = mock.Mock()


class _ObservedExit(Exception):
    pass


def _watch_commands(mode, commands):
    local, remote = socket.socketpair()
    gate, result_gate = threading.Event(), threading.Event()
    written = threading.Event()
    exits = []
    nonce = "a" * 32

    def exit_watch(code):
        exits.append(code)
        raise _ObservedExit()

    def watch():
        try:
            fake_agent._watch(local, time.monotonic() + 3, gate,
                              result_gate if mode == "output-control" else None,
                              nonce, written)
        except _ObservedExit:
            pass

    thread = threading.Thread(target=watch, daemon=True)
    with mock.patch.object(fake_agent.os, "_exit", side_effect=exit_watch):
        try:
            thread.start()
            remote.sendall(b"".join(command.encode("ascii") + b"\n" for command in commands))
            thread.join(timeout=1)
        finally:
            remote.close()
            local.close()
            thread.join(timeout=1)
    return exits, gate.is_set(), result_gate.is_set(), thread.is_alive(), nonce


def _checkpoint(index, data, revision, offset):
    frame = json.loads(data.splitlines()[0])
    return {
        "lifecycle_revision": revision, "ownership_revision": 2, "ownership_phase": 2,
        "stdout_offset": offset, "stderr_offset": 0,
        "result_committed": False, "exit": "unobserved", "drained": False,
        "input_closed": False, "loss": False, "observation_gap": False,
        "event_projection_truncated": False,
        "stdout": {"device": 1, "inode": 2, "length": len(data),
                   "sha256": hashlib.sha256(data).hexdigest(), "data": data},
        "stderr": {"device": 1, "inode": 3, "length": 0,
                   "sha256": hashlib.sha256(b"").hexdigest(), "data": b""},
        "observed_at": index, "session": frame.get("session_id"),
    }


def _baseline(nonce):
    return (json.dumps({"type": "system", "subtype": "init", "session_id": nonce,
                        "tools": [{"name": "Read"}]}).encode() + b"\n")


def _gated(nonce):
    frames = [json.loads(_baseline(nonce))]
    frames += [{"type": "assistant", "session_id": nonce,
                "message": {"id": "%s-stdout-%d" % (nonce, index),
                            "content": [{"type": "text", "text": "d16 finite output"}]}}
               for index in range(4)]
    return b"".join(json.dumps(frame).encode() + b"\n" for frame in frames)


def _observation(stdout_offset, *, stderr_offset=0, input_closed=0, result="-", exit="u",
                 drained=0, loss=0, gap=0, truncated=0, obligations=0,
                 requirement=0, scan="-", normalized=0, omitted=0, witness="-"):
    fields = (result, exit, str(drained), str(input_closed), str(loss),
              str(stdout_offset), str(stderr_offset), str(gap), str(truncated),
              str(obligations), str(requirement), scan, str(normalized),
              str(omitted), witness)
    return "\n".join(fields)


def _capture_fixture(base, *, stdout=b"init\n", stderr=b"", lifecycle_rows=1,
                    ownership_rows=1, schema=9, meta_version=1,
                    meta_generation=None, store_generation=None, owner=None, fake=None,
                    lifecycle_revision=4, ownership_revision=7, phase=2,
                    cancelled=0, cancel_seq=None, cancel_reason=None, cancel_at=None,
                    lifecycle_attempt=None, lifecycle_generation=None,
                    ownership_attempt=None, ownership_generation=None, observation=None):
    base = Path(base).resolve()
    binding = {"generation": "a" * 32, "operation": "b" * 32,
               "task": "task", "attempt": "c" * 32}
    meta_generation = meta_generation or binding["generation"]
    store_generation = store_generation or binding["generation"]
    owner = owner or Identity(100, 1, 2, "12345678-1234-4234-8234-123456789abc")
    fake = fake or Identity(101, 3, 4, "12345678-1234-4234-8234-123456789abc")
    roles = {"owner": {"identity": owner}, "fake": {"identity": fake}}
    payload = base / "state" / "private-payload" / binding["generation"] / "task" / binding["attempt"]
    payload.mkdir(parents=True)
    stdout_path, stderr_path = payload / "stdout.raw", payload / "stderr.raw"
    stdout_path.write_bytes(stdout)
    stderr_path.write_bytes(stderr)
    observation = observation if observation is not None else _observation(len(stdout))
    owner_text = f"{owner.pid}:{owner.start_seconds}:{owner.start_microseconds}:{owner.boot_uuid}"
    fake_text = f"{fake.pid}:{fake.start_seconds}:{fake.start_microseconds}:{fake.boot_uuid}"
    database = base / "state" / "store.sqlite3"
    with closing(sqlite3.connect(database)) as connection:
        connection.executescript("""
            CREATE TABLE store_identity(singleton INTEGER, generation TEXT);
            CREATE TABLE ownership_meta(singleton INTEGER, version INTEGER, generation TEXT);
            CREATE TABLE lifecycle_records(task TEXT, operation TEXT, attempt TEXT, generation TEXT,
                revision INTEGER, cancel_seq INTEGER, cancel_reason TEXT, cancel_at INTEGER,
                observation TEXT);
            CREATE TABLE ownership_records(operation TEXT, attempt TEXT, generation TEXT,
                revision INTEGER, phase INTEGER, cancelled INTEGER, owner_process TEXT, child TEXT);
        """)
        connection.execute(f"PRAGMA user_version={int(schema)}")
        connection.execute("INSERT INTO store_identity VALUES(1, ?)", (store_generation,))
        connection.execute("INSERT INTO ownership_meta VALUES(1, ?, ?)",
                            (meta_version, meta_generation))
        for _ in range(lifecycle_rows):
            connection.execute("INSERT INTO lifecycle_records VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)",
                                (binding["task"], binding["operation"],
                                 lifecycle_attempt or binding["attempt"],
                                 lifecycle_generation or binding["generation"],
                                 lifecycle_revision, cancel_seq,
                                 cancel_reason, cancel_at, observation))
        for _ in range(ownership_rows):
            connection.execute("INSERT INTO ownership_records VALUES(?, ?, ?, ?, ?, ?, ?, ?)",
                                (binding["operation"], ownership_attempt or binding["attempt"],
                                 ownership_generation or binding["generation"],
                                 ownership_revision, phase, cancelled, owner_text, fake_text))
        connection.commit()
    return base, database, binding, roles, stdout_path, stderr_path


def _update_lifecycle(database, task, revision, observation):
    with closing(sqlite3.connect(database)) as connection:
        connection.execute("UPDATE lifecycle_records SET revision=?, observation=? WHERE task=?",
                           (revision, observation, task))
        connection.commit()


def _update_ownership(database, operation, revision, phase):
    with closing(sqlite3.connect(database)) as connection:
        connection.execute("UPDATE ownership_records SET revision=?, phase=? WHERE operation=?",
                           (revision, phase, operation))
        connection.commit()
