"""Black-box regression: concurrent `harflow-ctl run`s on one initialized root.

Eight runs started together contend for `io.lock` at their last checks before T0 and at the owner and
writer opens. Each must end as a definite outcome: a started task (exit 0 with a `task_id`) or the
definite `state_busy` refusal. None may end as an unknown launch outcome (exit 3). After every started
task reports `completed`, no `__task-owner` process of the root may remain. Owners are identified by
their pid and the state root in their argv, and only those recorded pids are ever signalled.
"""

import concurrent.futures
import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import time
import unittest

from ctl_support import CtlCase, binary, run
import concurrent_run_support as diagnostic
from test_ctl_empty_root import CLAUDE_VERSION, FAKE, STEPS, make_private

SUPPORTED = platform.system() == "Darwin" and platform.machine() == "arm64"
RUNS = 8
ROUNDS = 3
SETTLE = 20


def owners_of(root, executable):
    """(pid, argv text) of every `__task-owner` whose argv names exactly this state root."""
    return diagnostic.ps_listing(root, executable)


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
        self.fixture_roots = set()
        self.children = []
        self.expected_binary = None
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
        executable = os.path.realpath(str(binary()))
        if self.expected_binary is not None and self.expected_binary != executable:
            raise RuntimeError("fixture binary changed")
        self.expected_binary = executable
        self.fixture_roots.add(root)
        child = subprocess.Popen(
            [executable, "run", "--backend", "claude", "--freedom", "unrestricted", "--repo", self.work,
             "--prompt", "Run the scripted task.", "--json"], env=self.environment(root, index, steps), cwd=self.work,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
            encoding="utf-8")
        self.children.append(child)
        return child

    def finish(self, child, timeout=90):
        stdout, stderr = child.communicate(timeout=timeout)
        return subprocess.CompletedProcess(child.args, child.returncode, stdout, stderr)

    def classify(self, done):
        """`started:<task>`, `busy` or `unknown`, from the JSON document and never from the exit code alone."""
        try:
            document = json.loads(done.stdout)
        except ValueError:
            return "unknown"
        if not isinstance(document, dict):
            return "unknown"
        task = document.get("result", {}).get("task_id") if isinstance(document.get("result"), dict) else None
        if done.returncode == 0 and isinstance(task, str) and diagnostic.NAME.fullmatch(task):
            return "started:" + task
        error = document.get("error")
        if done.returncode == 1 and isinstance(error, dict) and error.get("code") == "state_busy":
            return "busy"
        return "unknown"

    def error_code(self, done):
        """Extract a bounded code from a definite refusal without retaining output."""
        try:
            document = json.loads(done.stdout)
            error = document.get("error") if isinstance(document, dict) else None
            code = error.get("code") if isinstance(error, dict) else None
            if done.returncode == 1 and isinstance(code, str) and re.fullmatch(r"[a-z][a-z0-9_]{0,63}", code):
                return code
        except (TypeError, ValueError):
            pass
        return "unavailable"

    def completed(self, task, root):
        end = time.monotonic() + 60
        while time.monotonic() < end:
            done = run(["status", task, "--json"], root=root, home=self.home, cwd=self.work)
            if done.returncode == 0 and json.loads(done.stdout)["task"]["status"] == "completed":
                return
            time.sleep(0.2)
        self.fail(f"task {task} did not complete")

    def record_owners(self, root):
        self.fixture_roots.add(root)
        for pid, command in owners_of(root, self.expected_binary):
            self.recorded[pid] = (root, command)

    def collect_owners(self, root):
        """Best effort only, so a diagnostic failure cannot replace the test result."""
        try:
            self.record_owners(root)
        except Exception:
            pass

    def reap_recorded(self):
        """SIGKILL only recorded pids that still run the same owner argv; never a pattern kill."""
        for root in self.fixture_roots:
            self.collect_owners(root)
        for pid, (root, command) in self.recorded.items():
            try:
                current = owners_of(root, self.expected_binary)
            except Exception:
                continue
            for survivor, argv in current:
                if survivor == pid and argv == command:
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass

    def evidence(self, root, prior, started, observations, unknown_codes=()):
        """Collect two bounded point-in-time samples without affecting assertions."""
        for sample in range(2):
            try:
                if sample:
                    time.sleep(0.15)
                data = diagnostic.snapshot(root, prior, set(started), self.children, self.expected_binary)
                data["observations"] = observations
                data["unknown_error_codes"] = unknown_codes
                print(diagnostic.format_evidence(data), file=sys.stderr)
            except Exception:
                print("concurrent fixture diagnostic unavailable", file=sys.stderr)

    def observe(self, child, launched):
        done = self.finish(child, timeout=90)
        return done, round(time.monotonic() - launched, 3)

    def launch_round(self, root, round_):
        """Start every CLI in order, then observe all results even if a waiter fails."""
        launches = []
        self.round_observations = []
        for index in range(RUNS):
            launched = time.monotonic()
            child = self.start(root, 1 + round_ * RUNS + index)
            launches.append((child, launched))
        results, errors = [], []
        with concurrent.futures.ThreadPoolExecutor(max_workers=RUNS) as pool:
            futures = [pool.submit(self.observe, *launch) for launch in launches]
            for index, future in enumerate(futures):
                try:
                    result = future.result()
                    results.append(result)
                    self.round_observations.append((index, *result))
                except Exception as error:
                    errors.append(error)
        if errors:
            raise errors[0]
        return [result[0] for result in results], [result[1] for result in results]

    def partial_evidence(self, root, prior):
        """Preserve completed waiter observations when another waiter failed."""
        try:
            observations, started, codes = [], [], []
            for index, done, seconds in getattr(self, "round_observations", []):
                outcome = self.classify(done)
                observations.append({"index": index, "seconds": seconds, "outcome": outcome})
                if outcome.startswith("started:"):
                    started.append(outcome.split(":", 1)[1])
                elif outcome == "unknown":
                    codes.append({"index": index, "code": self.error_code(done)})
            self.evidence(root, prior, started, observations, codes)
        except Exception:
            self.evidence(root, prior, [], [])

    def wait_for_no_owner(self, root):
        end = time.monotonic() + SETTLE
        while time.monotonic() < end:
            self.record_owners(root)
            if not owners_of(root, self.expected_binary):
                return []
            time.sleep(0.25)
        return owners_of(root, self.expected_binary)

    def test_positive_control_a_running_task_has_an_owner_that_owners_of_finds(self):
        """While a started task still runs its owner is listed, so an empty list later is not vacuous."""
        root = os.path.join(self.base, "state-control")
        self.fixture_roots.add(root)
        make_private(root)
        done = self.finish(self.start(root, 900, "read,init,sleep:4000,result,eofwait,exit:0"))
        task = self.classify(done)
        self.assertTrue(task.startswith("started:"), f"launch outcome: {task}, exit={done.returncode}")
        self.record_owners(root)
        self.assertTrue(owners_of(root, self.expected_binary), "no owner found for a task that is still running")
        self.completed(task.split(":", 1)[1], root)
        self.assertEqual(self.wait_for_no_owner(root), [])

    def test_eight_concurrent_runs_on_an_initialized_root_are_never_unknown_and_leave_no_owner(self):
        root = os.path.join(self.base, "state-concurrent")
        self.fixture_roots.add(root)
        try:
            self.check_concurrent_runs(root)
        finally:
            self.collect_owners(root)

    def check_concurrent_runs(self, root):
        make_private(root)
        first = self.finish(self.start(root, 0))
        task = self.classify(first)
        self.assertTrue(task.startswith("started:"), f"launch outcome: {task}, exit={first.returncode}")
        self.completed(task.split(":", 1)[1], root)
        self.assertEqual(self.inspect(root)["reason"], "compatible")
        self.assertEqual(self.wait_for_no_owner(root), [], "the initializing run's owner never exited")

        for round_ in range(ROUNDS):
            with self.subTest(round=round_):
                prior = diagnostic.baseline(root)
                try:
                    done, timings = self.launch_round(root, round_)
                except subprocess.TimeoutExpired:
                    self.collect_owners(root)
                    try:
                        self.partial_evidence(root, prior)
                    except Exception:
                        pass
                    raise
                outcomes = [self.classify(one) for one in done]
                started = [kind.split(":", 1)[1] for kind in outcomes if kind.startswith("started:")]
                self.collect_owners(root)
                unknown = [one.returncode for one, kind in zip(done, outcomes) if kind == "unknown"]
                observations = [{"index": i, "seconds": seconds, "outcome": kind}
                                for i, (seconds, kind) in enumerate(zip(timings, outcomes))]
                codes = [{"index": i, "code": self.error_code(one)}
                         for i, (one, kind) in enumerate(zip(done, outcomes)) if kind == "unknown"]
                if unknown:
                    self.evidence(root, prior, started, observations, codes)
                self.assertEqual(unknown, [], f"unknown launch outcomes in round {round_}: {outcomes}")
                print(f"round {round_}: started={len(started)} state_busy={outcomes.count('busy')}", file=sys.stderr)
                self.assertTrue(started, f"no run started a task in round {round_}: {outcomes}")
                self.assertEqual(len(set(started)), len(started), "a task id was reported twice")
                for task in started:
                    try:
                        self.completed(task, root)
                    except AssertionError:
                        self.evidence(root, prior, started, observations)
                        raise
                try:
                    survivors = self.wait_for_no_owner(root)
                except (OSError, ValueError, subprocess.SubprocessError):
                    self.evidence(root, prior, started, observations)
                    raise
                if survivors:
                    self.evidence(root, prior, started, observations)
                self.assertEqual(
                    [pid for pid, _ in survivors], [],
                    f"owners still running after every started task completed (round {round_})")
        self.assertEqual(self.inspect(root)["reason"], "compatible")


if __name__ == "__main__":
    unittest.main()
