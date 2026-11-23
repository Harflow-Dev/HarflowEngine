"""Black-box regression: concurrent `harflow-ctl run`s on one initialized root.

Eight runs started together contend for `io.lock` at their last checks before T0 and at the owner and
writer opens. Each must end as a definite outcome: a started task (exit 0 with a `task_id`) or the
definite `state_busy` refusal. None may end as an unknown launch outcome (exit 3). After every started
task reports `completed`, no `__task-owner` process of the root may remain. Owners are identified by
their pid and the state root in their argv, and only those recorded pids are ever signalled.
"""

import glob
import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import time
import unittest

from ctl_support import CtlCase, binary, run
from test_ctl_empty_root import CLAUDE_VERSION, FAKE, STEPS, make_private

SUPPORTED = platform.system() == "Darwin" and platform.machine() == "arm64"
RUNS = 8
ROUNDS = 3
SETTLE = 20


def owners_of(root):
    """(pid, argv text) of every `__task-owner` whose argv names exactly this state root."""
    listing = subprocess.run(["/bin/ps", "-axww", "-o", "pid=,command="], capture_output=True,
                             encoding="utf-8", check=True).stdout
    found = []
    for line in listing.splitlines():
        pid, _, command = line.strip().partition(" ")
        if "__task-owner" in command.split() and command.endswith(" " + root) and pid.isdigit():
            found.append((int(pid), command))
    return found


def retain_causes(root):
    """The retained-owner cause files below the root's private payload, by path."""
    found = {}
    for path in glob.glob(os.path.join(root, "private-payload", "*", "*", "*", "owner-retained.cause")):
        try:
            with open(path, encoding="utf-8", errors="replace") as handle:
                found[path] = handle.read().strip()
        except OSError as error:
            found[path] = f"unreadable: {error}"
    return found


@unittest.skipUnless(SUPPORTED, "run starts a detached owner: macOS arm64 only")
class ConcurrentRunTests(CtlCase):
    def setUp(self):
        super().setUp()
        self.bin = os.path.join(self.base, "bin")
        self.gates = os.path.join(self.base, "gates")
        os.mkdir(self.bin)
        os.mkdir(self.gates)
        shutil.copy(FAKE, os.path.join(self.bin, "claude"))
        os.chmod(os.path.join(self.bin, "claude"), 0o755)
        self.recorded = {}  # pid -> argv: the only processes this test may ever signal
        self.addCleanup(self.reap_recorded)

    def environment(self, root, index, steps=STEPS):
        return {
            "PATH": f"{self.bin}:/usr/bin:/bin", "HOME": self.home, "HARFLOW_STATE_ROOT": root, "FAKE_STEPS": steps,
            "FAKE_VERSION": CLAUDE_VERSION, "FAKE_GATES": self.gates,
            "FAKE_LOG": os.path.join(self.base, f"starts-{index}.log"),
            "FAKE_PIDFILE": os.path.join(self.base, f"desc-{index}.pid"),
            "FAKE_OUTLOG": os.path.join(self.base, f"out-{index}.log"),
            "FAKE_ERRLOG": os.path.join(self.base, f"err-{index}.log"),
        }

    def start(self, root, index, steps=STEPS):
        return subprocess.Popen(
            [str(binary()), "run", "--backend", "claude", "--freedom", "unrestricted", "--repo", self.work,
             "--prompt", "Run the scripted task.", "--json"], env=self.environment(root, index, steps), cwd=self.work,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
            encoding="utf-8")

    def finish(self, child, timeout=90):
        stdout, stderr = child.communicate(timeout=timeout)
        return subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr)

    def classify(self, done):
        """`started:<task>`, `busy` or `unknown`, from the JSON document and never from the exit code alone."""
        try:
            document = json.loads(done.stdout)
        except ValueError:
            return "unknown"
        if done.returncode == 0 and isinstance(document.get("result"), dict) and document["result"].get("task_id"):
            return "started:" + document["result"]["task_id"]
        error = document.get("error")
        if done.returncode == 1 and isinstance(error, dict) and error.get("code") == "state_busy":
            return "busy"
        return "unknown"

    def completed(self, task, root):
        end = time.monotonic() + 60
        while time.monotonic() < end:
            done = run(["status", task, "--json"], root=root, home=self.home, cwd=self.work)
            if done.returncode == 0 and json.loads(done.stdout)["task"]["status"] == "completed":
                return
            time.sleep(0.2)
        self.fail(f"task {task} did not complete")

    def record_owners(self, root):
        for pid, command in owners_of(root):
            self.recorded[pid] = command

    def reap_recorded(self):
        """SIGKILL only recorded pids that still run the same owner argv; never a pattern kill."""
        for pid, command in self.recorded.items():
            for survivor, argv in owners_of(command.split()[-1]):
                if survivor == pid and argv == command:
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def wait_for_no_owner(self, root):
        end = time.monotonic() + SETTLE
        while time.monotonic() < end:
            self.record_owners(root)
            if not owners_of(root):
                return []
            time.sleep(0.25)
        return owners_of(root)

    def test_positive_control_a_running_task_has_an_owner_that_owners_of_finds(self):
        """While a started task still runs its owner is listed, so an empty list later is not vacuous."""
        root = os.path.join(self.base, "state-control")
        make_private(root)
        done = self.finish(self.start(root, 900, "read,init,sleep:4000,result,eofwait,exit:0"))
        task = self.classify(done)
        self.assertTrue(task.startswith("started:"), (done.returncode, done.stdout, done.stderr))
        self.record_owners(root)
        self.assertTrue(owners_of(root), "no owner found for a task that is still running")
        self.completed(task.split(":", 1)[1], root)
        self.assertEqual(self.wait_for_no_owner(root), [])

    def test_eight_concurrent_runs_on_an_initialized_root_are_never_unknown_and_leave_no_owner(self):
        root = os.path.join(self.base, "state-concurrent")
        make_private(root)
        first = self.finish(self.start(root, 0))
        task = self.classify(first)
        self.assertTrue(task.startswith("started:"), (first.returncode, first.stdout, first.stderr))
        self.completed(task.split(":", 1)[1], root)
        self.assertEqual(self.inspect(root)["reason"], "compatible")
        self.assertEqual(self.wait_for_no_owner(root), [], "the initializing run's owner never exited")

        for round_ in range(ROUNDS):
            with self.subTest(round=round_):
                children = [self.start(root, 1 + round_ * RUNS + index) for index in range(RUNS)]
                done = [self.finish(child) for child in children]
                outcomes = [self.classify(one) for one in done]
                unknown = [(one.returncode, one.stdout, one.stderr)
                           for one, kind in zip(done, outcomes) if kind == "unknown"]
                self.assertEqual(unknown, [], f"unknown launch outcomes in round {round_}: {outcomes}")
                started = [kind.split(":", 1)[1] for kind in outcomes if kind.startswith("started:")]
                print(f"round {round_}: started={len(started)} state_busy={outcomes.count('busy')}", file=sys.stderr)
                self.assertTrue(started, f"no run started a task in round {round_}: {outcomes}")
                self.assertEqual(len(set(started)), len(started), "a task id was reported twice")
                for task in started:
                    self.completed(task, root)
                survivors = self.wait_for_no_owner(root)
                self.assertEqual(
                    survivors, [],
                    f"owners still running after every started task completed (round {round_}); "
                    f"retain causes: {json.dumps(retain_causes(root), indent=1)}")
        self.assertEqual(self.inspect(root)["reason"], "compatible")


if __name__ == "__main__":
    unittest.main()
