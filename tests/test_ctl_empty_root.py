"""Black-box tests of the empty-root rules of `harflow-ctl`.

A root holding only this engine's own lock files is an empty root: reads and control operations answer as they
do for an empty directory and create nothing, and `run` initializes it in place. Every other unmarked root,
including the other engine's lock names and layout, is refused as `unmarked_nonempty`. A `run` that is refused
before T0 reports the same `state_incompatible` document a read of the root gives and leaves the root as found.
The Python engine is the oracle for the outcome classes; no byte of the Rust layout is read here.
"""

import fcntl
import json
import os
import platform
import shutil
import subprocess
import time
import unittest
from pathlib import Path

import ctl_rows
from ctl_support import ROOT, CtlCase, binary, one_document, run
from seed_support import A
from platform_scope import CONTROL

SUPPORTED = platform.system() == "Darwin" and platform.machine() == "arm64"
FAKE = ROOT / "crates" / "hf-host" / "src" / "task_runtime" / "tests" / "fake_claude.py"
STEPS = "read,init,text,result,eofwait,exit:0"
CLAUDE_VERSION = "2.1.322"
WINDOW = ("--since", "2026-01-01T00:00:00+00:00", "--before", "2026-02-01T00:00:00+00:00")
OWN_LOCKS = ("store.lock", "io.lock")

# Every read and control operation, with the outcome Python gives on a root with no store.
OPERATIONS = [
    (("list",), 0, "result"),
    (("list", "--since", "1d"), 0, "result"),
    (("status", A), 1, "unknown_task"),
    (("status-batch", "--task-ids", A), 0, "result"),
    (("task-list-page",), 0, "result"),
    (("task-list-page", "--predecessor-task-id", A), 1, "unknown_task"),
    (("task-events", A), 1, "unknown_task"),
    (("task-prompt", A), 1, "unknown_task"),
    (("task-artifacts", A), 1, "artifact_error"),
    (("recovery-activity", A), 1, "unknown_task"),
    (("interaction-events",), 0, "result"),
    (("statistics-page", *WINDOW), 0, "result"),
    (("cancel", A), 1, "unknown_task"),
    (("resume", A), 1, "invalid_params"),
]


# The operations the task-control slices serve; elsewhere they are not commands or are refused.
CONTROL_OPERATIONS = ("task-artifacts", "cancel", "resume")


def make_private(path):
    os.makedirs(path, exist_ok=True)
    os.chmod(path, 0o700)


def make_own_locks(root):
    make_private(root)
    for name in OWN_LOCKS:
        descriptor = os.open(os.path.join(root, name), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        os.close(descriptor)


def tree(root):
    """Every entry under the root with its inode, mode, size and content: nothing may differ after a refusal."""
    found = {}
    for current, directories, files in os.walk(root):
        for name in directories + files:
            path = os.path.join(current, name)
            info = os.lstat(path)
            body = b""
            if os.path.isfile(path) and not os.path.islink(path):
                with open(path, "rb") as handle:
                    body = handle.read()
            found[os.path.relpath(path, root)] = (info.st_ino, info.st_mode, info.st_size, info.st_mtime_ns, body)
    return found


def outcome(done, root):
    """The returncode and the error code (or `result`) of one `--json` document, with the root named neutrally."""
    text = done.stdout.replace(root, "<root>")
    try:
        document = json.loads(text)
    except ValueError:
        return done.returncode, "no-document", None
    error = document.get("error")
    if error is None:
        return done.returncode, "result" if "result" in document or "tasks" in document else "document", None
    return done.returncode, error["code"], error.get("data")


class EmptyRootReadTests(CtlCase):
    def roots(self):
        locks = os.path.join(self.base, "locks")
        empty = os.path.join(self.base, "empty")
        make_own_locks(locks)
        make_private(empty)
        return {"missing": os.path.join(self.base, "missing"), "empty": empty, "own locks": locks}

    def test_every_operation_answers_alike_on_a_missing_empty_and_own_lock_root_and_creates_nothing(self):
        for label, root in self.roots().items():
            before = tree(self.base)
            for args, code, kind in OPERATIONS:
                if args[0] in CONTROL_OPERATIONS and not CONTROL:
                    continue
                with self.subTest(root=label, args=args):
                    done = self.ctl(*args, "--json", root=root)
                    got = outcome(done, root)
                    self.assertEqual(got[:2], (code, kind), done.stderr)
                    self.assertEqual(tree(self.base), before)
            self.assertEqual(os.path.lexists(root), label != "missing")

    def test_state_inspect_calls_the_own_lock_root_ready_and_offers_no_recovery(self):
        root = self.roots()["own locks"]
        result = self.inspect(root)
        self.assertEqual((result["status"], result["reason"]), ("ready", "compatible"))
        self.assertIs(result["recovery_supported"], False)
        self.assertNotIn("recovery", result)

    def test_the_other_engines_lock_names_and_layout_are_not_empty(self):
        cases = {
            "python lock": lambda: self.write(".harflow-store.lock", b""),
            "python pending marker": lambda: self.write(".harflow-store.json.pending", b"{}"),
            "legacy layout": lambda: [os.makedirs(os.path.join(self.state, name)) for name in ctl_rows.LEGACY],
            "own locks and a stray file": lambda: (make_own_locks(self.state), self.write("stray", b"x")),
            "only the sqlite shared-memory index": lambda: self.write("store.sqlite3-shm", b""),
        }
        for label, build in cases.items():
            with self.subTest(root=label):
                self.setUp()
                try:
                    make_private(self.state)
                    build()
                    for args in (("state-inspect",), ("list",), ("status", A)):
                        done = self.ctl(*args, "--json")
                        if args[0] == "state-inspect":
                            result = one_document(done)["result"]
                            self.assertEqual((result["status"], result["reason"]), ("incompatible", "unmarked_nonempty"))
                        else:
                            self.assertEqual(outcome(done, self.state)[1], "state_incompatible")
                finally:
                    self.cleanup()

    def test_an_own_lock_that_is_not_a_regular_file_is_an_invalid_marker(self):
        for name in OWN_LOCKS:
            with self.subTest(lock=name):
                self.setUp()
                try:
                    make_private(os.path.join(self.state, name))
                    self.assertEqual(self.inspect()["reason"], "invalid_marker")
                    self.assertEqual(outcome(self.ctl("list", "--json"), self.state)[1], "state_incompatible")
                finally:
                    self.cleanup()


@unittest.skipUnless(SUPPORTED, "run starts a detached owner: macOS arm64 only")
class RunOnAnExistingRootTests(CtlCase):
    def setUp(self):
        super().setUp()
        self.bin = os.path.join(self.base, "bin")
        self.gates = os.path.join(self.base, "gates")
        os.mkdir(self.bin)
        os.mkdir(self.gates)
        shutil.copy(FAKE, os.path.join(self.bin, "claude"))
        os.chmod(os.path.join(self.bin, "claude"), 0o755)
        self.log = os.path.join(self.base, "starts.log")

    def environment(self, root):
        return {
            "PATH": f"{self.bin}:/usr/bin:/bin", "HOME": self.home, "HARFLOW_STATE_ROOT": root, "FAKE_STEPS": STEPS,
            "FAKE_VERSION": CLAUDE_VERSION, "FAKE_GATES": self.gates, "FAKE_LOG": self.log,
            "FAKE_PIDFILE": os.path.join(self.base, "desc.pid"), "FAKE_OUTLOG": os.path.join(self.base, "out.log"),
            "FAKE_ERRLOG": os.path.join(self.base, "err.log"),
        }

    def start(self, root, *extra, prompt="Run the scripted task."):
        """The shape of the live run that failed: a closed environment, a direct spawn in a new session."""
        return subprocess.Popen(
            [str(binary()), "run", "--backend", "claude", "--freedom", "unrestricted", "--repo", self.work,
             "--prompt", prompt, *extra], env=self.environment(root), cwd=self.work, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True, encoding="utf-8")

    def finish(self, child, timeout=60):
        stdout, stderr = child.communicate(timeout=timeout)
        return subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr)

    def task_of(self, done):
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        task = one_document(done)["result"]["task_id"]
        self.assertRegex(task, r"^[0-9a-f]{32}$")
        return task

    def completed(self, task, root):
        """The detached owner finishes the scripted agent; wait so nothing outlives the case."""
        end = time.monotonic() + 60
        while time.monotonic() < end:
            done = run(["status", task, "--json"], root=root, home=self.home, cwd=self.work)
            if done.returncode == 0 and json.loads(done.stdout)["task"]["status"] == "completed":
                return
            time.sleep(0.2)
        self.fail(f"task {task} did not complete")

    def test_run_starts_a_task_on_a_missing_an_empty_and_an_own_lock_root(self):
        for label in ("missing", "empty", "own locks"):
            with self.subTest(root=label):
                root = os.path.join(self.base, f"state-{label.replace(' ', '-')}")
                if label == "empty":
                    make_private(root)
                if label == "own locks":
                    make_own_locks(root)
                inode = os.stat(root).st_ino if os.path.exists(root) else None
                task = self.task_of(self.finish(self.start(root, "--json")))
                self.assertEqual(os.stat(root).st_mode & 0o777, 0o700)
                if inode is not None:
                    self.assertEqual(os.stat(root).st_ino, inode, "an existing root is initialized in place")
                self.completed(task, root)
                self.assertEqual(self.inspect(root)["reason"], "compatible")

    def test_two_runs_started_together_on_an_empty_root_leave_one_initialized_store_and_start_a_task(self):
        # Two simultaneous runs contend for the initialization of one empty root. Whatever the outcome of
        # the loser (a second launch on one root can end unknown after T0, with or without this change),
        # the root must end as exactly one healthy store and at least one run must have started a task.
        root = os.path.join(self.base, "state-race")
        make_private(root)
        children = [self.start(root, "--json") for _ in range(2)]
        done = [self.finish(child) for child in children]
        started = [self.task_of(one) for one in done if one.returncode == 0]
        self.assertTrue(started, [(one.returncode, one.stdout) for one in done])
        for one in done:
            self.assertIn(one.returncode, (0, 1, 3), one.stdout)
        for task in started:
            self.completed(task, root)
        self.assertEqual(self.inspect(root)["reason"], "compatible")

    def test_run_on_a_stray_root_is_refused_with_the_reads_document_and_leaves_the_root_as_found(self):
        root = os.path.join(self.base, "state-stray")
        make_private(root)
        self.write("stray.txt", b"mine", root=root)
        before = tree(root)
        done = self.finish(self.start(root, "--json"))
        self.assertEqual(done.returncode, 1, done.stdout)
        document = one_document(done)
        self.assertEqual(document["error"]["code"], "state_incompatible")
        self.assertEqual(document["error"]["data"]["reason"], "unmarked_nonempty")
        read = one_document(self.ctl("list", "--json", root=root))
        self.assertEqual(document["error"], read["error"], "the same code, message and data as a read")
        self.assertEqual(tree(root), before)
        self.assertFalse(os.path.exists(self.log), "the agent was never started")

    def test_text_mode_renders_the_state_refusal_on_standard_error_only(self):
        root = os.path.join(self.base, "state-text")
        make_private(root)
        self.write("stray.txt", b"x", root=root)
        done = self.finish(self.start(root))
        self.assertEqual((done.returncode, done.stdout), (1, ""))
        self.assertEqual(done.stderr, "harflow-ctl: error: Unmarked state root contains data\n")

    def test_every_refusal_reason_of_a_run_matches_the_read_and_leaves_the_root_as_found(self):
        rows = [
            ("unmarked_nonempty", ctl_rows.stray_file), ("unmarked_nonempty", ctl_rows.lock_only),
            ("unmarked_nonempty", ctl_rows.legacy_dirs), ("invalid_marker", ctl_rows.marker_is_a_directory),
            ("invalid_marker", ctl_rows.rust_malformed_identity), ("foreign_store", ctl_rows.foreign_product),
            ("foreign_store", ctl_rows.rust_foreign_database), ("newer_store", ctl_rows.rust_future_identity),
            ("unsupported_layout", ctl_rows.python_store), ("unsupported_layout", ctl_rows.rust_older_identity),
            ("recovery_interrupted", ctl_rows.interrupted_other_root),
            ("recovery_interrupted", ctl_rows.interrupted_planned),
            ("infrastructure_unavailable", ctl_rows.interrupted_garbage),
        ]
        for reason, build in rows:
            with self.subTest(reason=reason, row=build.__name__):
                self.setUp()
                try:
                    build(self)
                    os.chmod(self.state, 0o700)
                    before = tree(self.state)
                    done = self.finish(self.start(self.state, "--json"))
                    self.assertEqual(done.returncode, 1, done.stdout)
                    error = one_document(done)["error"]
                    self.assertEqual((error["code"], error["data"]["reason"]), ("state_incompatible", reason))
                    self.assertEqual(error, one_document(self.ctl("list", "--json"))["error"])
                    self.assertEqual(tree(self.state), before, "no file created, replaced or removed")
                    self.assertFalse(os.path.exists(self.log), "no probe or spawn")
                finally:
                    self.cleanup()

    def test_a_busy_root_ends_the_run_as_state_busy_and_leaves_no_task_or_record(self):
        root = os.path.join(self.base, "state-busy")
        make_own_locks(root)
        descriptors = []
        for name in OWN_LOCKS:
            descriptor = os.open(os.path.join(root, name), os.O_RDWR)
            descriptors.append(descriptor)
            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
            try:  # Linux keeps record locks apart from flock; macOS treats them as one lock.
                fcntl.lockf(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError:
                pass
        try:
            done = self.finish(self.start(root, "--json"), timeout=90)
        finally:
            for descriptor in descriptors:
                os.close(descriptor)
        self.assertEqual(done.returncode, 1, done.stdout)
        error = one_document(done)["error"]
        self.assertEqual(error["code"], "state_busy")
        self.assertNotIn("data", error)
        self.assertEqual(sorted(os.listdir(root)), sorted(OWN_LOCKS), "no store file, no task, no launch record")
        self.assertFalse(os.path.exists(self.log))
        self.assertEqual(outcome(self.ctl("list", "--json", root=root), root)[:2], (0, "result"))


if __name__ == "__main__":
    unittest.main()
