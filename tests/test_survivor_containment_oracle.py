"""Independent oracle for report-only survivor containment, driving the built harflow-ctl.

The oracle is this file alone: its own process observation (`ps`), its own socket protocol with
the fake agent's probes, and its own report rules. Nothing is shared with the Rust codec or the
Rust real-process test. Probes are cooperative: each registers with the oracle socket and exits
on the `exit` command or on end of file. No process is ever signalled by pid; a probe that does
not exit within its bound fails the test and is left for the owner to inspect. The root and home
are private to each test; the real ~/.harflow is never used.
"""

import json
import os
import platform
import shutil
import socket
import subprocess
import threading
import time
import unittest

from ctl_support import CtlCase
from test_ctl_empty_root import CLAUDE_VERSION, FAKE, make_private

SUPPORTED = platform.system() == "Darwin" and platform.machine() == "arm64"
TERMINAL = ("completed", "failed", "timed_out", "cancelled")
REASONS = (
    "binding_unavailable", "collection_incomplete", "collection_truncated", "evidence_unavailable",
    "final_scan_not_recorded", "refresh_incomplete", "root_exited_unattributable", "sampling_interval",
)
SETSID = "read,init,setsid_descendant,gate:a,text,result,eofwait,exit:0"


def ps_row(pid):
    """(ppid, pgid, lstart, state) of a pid as `ps` reports it, or None when it is gone."""
    done = subprocess.run(
        ["/bin/ps", "-o", "ppid=,pgid=,stat=,lstart=", "-p", str(pid)],
        capture_output=True, encoding="utf-8",
    )
    fields = done.stdout.split()
    if done.returncode != 0 and not done.stdout.strip() and not done.stderr.strip():
        return None  # `ps` says there is no such process: positive exit evidence
    if done.returncode != 0 or len(fields) < 4:
        raise AssertionError(f"ps could not decide about {pid}: {done.returncode} {done.stderr!r}")
    return int(fields[0]), int(fields[1]), " ".join(fields[3:]), fields[2]


def epoch(lstart):
    return int(time.mktime(time.strptime(lstart, "%a %b %d %H:%M:%S %Y")))


class Oracle:
    """The registration socket of the probes, with the cooperative release commands."""

    def __init__(self, path):
        self.path = path
        self.registrations = []
        self.lock = threading.Lock()
        self.stop = threading.Event()
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path)
        self.server.listen(16)
        self.server.settimeout(0.1)
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()

    def serve(self):
        while not self.stop.is_set():
            try:
                connection, _ = self.server.accept()
            except (socket.timeout, OSError):
                continue
            connection.settimeout(5)
            data = b""
            try:
                while not data.endswith(b"\n"):
                    chunk = connection.recv(4096)
                    if not chunk:
                        break
                    data += chunk
                registration = json.loads(data)
            except (OSError, ValueError):
                connection.close()
                continue
            with self.lock:
                self.registrations.append((registration, connection))

    def wait_for(self, count, timeout=20):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            with self.lock:
                if len(self.registrations) >= count:
                    return [r for r, _ in self.registrations]
            time.sleep(0.05)
        raise AssertionError(f"only {len(self.registrations)} of {count} probes registered")

    def release_all(self):
        with self.lock:
            for _, connection in self.registrations:
                try:
                    connection.sendall(b"exit\n")
                except OSError:
                    pass

    def close(self):
        self.stop.set()
        self.thread.join(timeout=2)
        with self.lock:
            for _, connection in self.registrations:
                connection.close()
            self.registrations = []
        self.server.close()
        try:
            os.unlink(self.path)
        except OSError:
            pass


class Gate:
    """One gate socket of the fake agent: it connects, then waits for a byte."""

    def __init__(self, path):
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path)
        self.server.listen(4)
        self.server.settimeout(0.1)
        self.connection = None

    def reached(self, timeout=20):
        end = time.monotonic() + timeout
        while self.connection is None and time.monotonic() < end:
            try:
                self.connection, _ = self.server.accept()
            except (socket.timeout, OSError):
                pass
        if self.connection is None:
            raise AssertionError("the fake never reached its gate")

    def release(self):
        self.reached()
        self.connection.sendall(b"1")

    def close(self):
        if self.connection is not None:
            self.connection.close()
        self.server.close()


@unittest.skipUnless(SUPPORTED, "survivor reporting: macOS arm64 only")
class SurvivorContainmentOracle(CtlCase):
    def setUp(self):
        super().setUp()
        self.bin = os.path.join(self.base, "bin")
        self.gates = os.path.join(self.base, "g")
        os.mkdir(self.bin)
        os.mkdir(self.gates)
        shutil.copy(FAKE, os.path.join(self.bin, "claude"))
        os.chmod(os.path.join(self.bin, "claude"), 0o755)
        make_private(self.state)
        self.probes = []  # (role, pid, lstart): the only processes this test watches
        self.oracle = Oracle(os.path.join(self.gates, "oracle"))
        self.agent_gate = Gate(os.path.join(self.gates, "a"))
        self.addCleanup(self.cooperative_cleanup)

    def cooperative_cleanup(self):
        """Release by command and by end of file only; report what is still running."""
        try:
            self.agent_gate.connection is not None and self.agent_gate.connection.sendall(b"1")
        except OSError:
            pass
        self.oracle.release_all()
        self.oracle.close()
        self.agent_gate.close()
        end = time.monotonic() + 10
        while self.alive_probes() and time.monotonic() < end:
            time.sleep(0.1)
        left = self.alive_probes()
        if left:
            print(f"unresponsive probes left for the owner (never signalled): {left}")

    def fake_env(self):
        return {
            "PATH": f"{self.bin}:/usr/bin:/bin", "FAKE_VERSION": CLAUDE_VERSION, "FAKE_GATES": self.gates,
            "FAKE_LOG": os.path.join(self.base, "starts.log"), "FAKE_PIDFILE": os.path.join(self.base, "desc.pid"),
            "FAKE_OUTLOG": os.path.join(self.base, "out.log"), "FAKE_ERRLOG": os.path.join(self.base, "err.log"),
            "FAKE_ORACLE": self.oracle.path,
        }

    def start(self, steps):
        env = self.fake_env()
        env["FAKE_STEPS"] = steps
        done = self.ctl(
            "run", "--backend", "claude", "--freedom", "unrestricted", "--repo", self.work,
            "--prompt", "Run the scripted task.", "--json", env=env, timeout=60,
        )
        self.assertEqual(done.returncode, 0, (done.stdout, done.stderr))
        return json.loads(done.stdout)["result"]["task_id"]

    def status(self, task):
        done = self.ctl("status", task, "--json")
        self.assertEqual(done.returncode, 0, (done.stdout, done.stderr))
        return json.loads(done.stdout)["task"]

    def wait_status(self, task, what, predicate, timeout=30):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            current = self.status(task)
            if predicate(current):
                return current
            time.sleep(0.25)
        self.fail(f"timed out waiting for {what}")

    def terminal(self, task):
        return self.wait_status(task, "a terminal task", lambda t: t["status"] in TERMINAL, timeout=40)

    def record(self, registration, reparent_ok=False):
        """The oracle's own `ps` must agree with what the probe reported about itself."""
        row = ps_row(registration["pid"])
        self.assertIsNotNone(row, registration)
        ppid, _, lstart, _ = row
        self.assertEqual(" ".join(registration["lstart"].split()), lstart)
        if not (reparent_ok and ppid == 1):
            self.assertEqual(ppid, registration["ppid"], registration)
        self.probes.append((registration["role"], registration["pid"], lstart))
        return registration["pid"], lstart

    def alive_probes(self):
        live = []
        for role, pid, lstart in self.probes:
            row = ps_row(pid)
            if row is not None and row[2] == lstart and "Z" not in row[3]:
                live.append((role, pid))
        return live

    def assert_all_exit(self, timeout=10):
        end = time.monotonic() + timeout
        while self.alive_probes() and time.monotonic() < end:
            time.sleep(0.1)
        self.assertEqual(self.alive_probes(), [], "unresponsive probes are left for the owner")

    def item_for(self, document, identity):
        pid, lstart = identity
        for item in (document or {}).get("items", []):
            found = item["identity"]
            if found["pid"] == pid and found["start_seconds"] == epoch(lstart):
                return item
        return None

    def assert_report(self, report, status):
        """The contract rules, written here from the candidate's description alone."""
        reasons = report["coverage_reasons"]
        self.assertEqual(reasons, sorted(set(reasons)), "sorted and unique")
        self.assertTrue(reasons and set(reasons) <= set(REASONS), reasons)
        self.assertEqual((report["method"], report["atomic"]), ("sampled_ancestry", False))
        self.assertIn(report["inventory"], ("partial", "unknown"))
        alive = False
        for item in report["items"]:
            self.assertEqual(item["basis"], "sampled_ancestry")
            self.assertTrue(2 <= len(item["chain"]) <= 8)
            self.assertEqual(len(set(item["chain"])), len(item["chain"]))
            nodes = [report["nodes"][index] for index in item["chain"]]
            self.assertEqual(nodes[0]["before"]["identity"], item["identity"])
            self.assertEqual(nodes[-1]["before"]["identity"], report["root"])
            for node in nodes:
                self.assertLessEqual(node["before"]["at"], node["after"]["at"])
            alive |= item["state"] == "alive"
        self.assertEqual(report["state"], "present" if alive else "unknown")
        marker = report["final_scan"]
        exited = "root_exited_unattributable" in reasons
        unrecorded = "final_scan_not_recorded" in reasons
        if marker is not None:
            self.assertTrue(exited and not unrecorded)
            for node in report["nodes"]:
                for phase in ("before", "after"):
                    self.assertGreater(marker["sequence"], node[phase]["sequence"])
                    self.assertGreaterEqual(marker["at"], node[phase]["at"])
        if status in TERMINAL:
            self.assertTrue(exited, reasons)
            self.assertTrue(marker is not None or unrecorded or "evidence_unavailable" in reasons, reasons)
        else:
            self.assertFalse(unrecorded, reasons)

    def test_setsid_probe_is_present_while_running_and_after_the_agent_exits(self):
        task = self.start(SETSID)
        self.agent_gate.reached()
        (registration,) = self.oracle.wait_for(1)
        self.assertEqual(registration["role"], "setsid")
        probe = self.record(registration)
        self.assertNotEqual(ps_row(registration["ppid"])[1], ps_row(probe[0])[1], "its own process group")

        running = self.wait_status(task, "the probe in status", lambda t: self.item_for(t.get("survivors"), probe))
        self.assertEqual(running["status"], "running")
        report = running["survivors"]
        self.assert_report(report, "running")
        self.assertEqual(report["state"], "present")
        self.assertEqual(self.item_for(report, probe)["state"], "alive")

        self.agent_gate.release()
        finished = self.terminal(task)
        self.assert_report(finished["survivors"], finished["status"])
        self.assertEqual(finished["survivors"]["state"], "present")
        self.assertEqual(self.item_for(finished["survivors"], probe)["state"], "alive")
        self.assertTrue(self.alive_probes(), "the probe outlives the agent")

        self.oracle.release_all()
        self.assert_all_exit()
        after = self.status(task)
        self.assert_report(after["survivors"], after["status"])
        self.assertEqual(after["survivors"]["state"], "unknown")

    def test_gated_doublefork_is_attributed_and_the_leaf_stays_alive_after_reparenting(self):
        middle = Gate(os.path.join(self.gates, "b"))
        self.addCleanup(middle.close)
        task = self.start("read,init,doublefork:b,gate:a,text,result,eofwait,exit:0")
        self.agent_gate.reached()
        registrations = {r["role"]: r for r in self.oracle.wait_for(2)}
        mid = self.record(registrations["df-mid"])
        leaf = self.record(registrations["df-leaf"], reparent_ok=True)
        self.assertEqual(registrations["df-leaf"]["ppid"], mid[0])
        middle.reached()

        attributed = self.wait_status(task, "the leaf attributed", lambda t: self.item_for(t.get("survivors"), leaf))
        item = self.item_for(attributed["survivors"], leaf)
        self.assertEqual(len(item["chain"]), 3, "leaf, intermediate, agent")
        pids = [attributed["survivors"]["nodes"][i]["before"]["identity"]["pid"] for i in item["chain"]]
        self.assertEqual(pids[:2], [leaf[0], mid[0]])

        middle.release()
        end = time.monotonic() + 10
        while (ps_row(leaf[0]) or (0,))[0] != 1 and time.monotonic() < end:
            time.sleep(0.1)
        self.assertEqual(ps_row(leaf[0])[0], 1, "the leaf was reparented to launchd")
        refreshed = self.status(task)
        self.assertEqual(self.item_for(refreshed["survivors"], leaf)["state"], "alive")
        self.assert_report(refreshed["survivors"], refreshed["status"])

        self.agent_gate.release()
        finished = self.terminal(task)
        self.assert_report(finished["survivors"], finished["status"])
        self.assertEqual(self.item_for(finished["survivors"], leaf)["state"], "alive")
        self.oracle.release_all()
        self.assert_all_exit()

    def test_cancel_reply_carries_survivors_beside_the_cascade_and_the_probe_survives(self):
        task = self.start(SETSID)
        self.agent_gate.reached()
        (registration,) = self.oracle.wait_for(1)
        probe = self.record(registration)
        self.wait_status(task, "the probe in status", lambda t: self.item_for(t.get("survivors"), probe))

        done = self.ctl("cancel", task, "--json")
        self.assertEqual(done.returncode, 0, (done.stdout, done.stderr))
        result = json.loads(done.stdout)["result"]
        self.assertNotIn("survivors", result["cascade"], "never inside the cascade")
        self.assert_report(result["survivors"], result["status"])
        self.assertEqual(self.item_for(result["survivors"], probe)["state"], "alive")

        finished = self.terminal(task)
        self.assertEqual(finished["status"], "cancelled")
        self.assert_report(finished["survivors"], "cancelled")
        self.assertEqual(self.item_for(finished["survivors"], probe)["state"], "alive")
        self.assertTrue(self.alive_probes(), "the cancelled agent's probe is not signalled")
        self.oracle.release_all()
        self.assert_all_exit()

    def test_full_status_only_and_never_in_a_brief_status(self):
        task = self.start(SETSID)
        self.agent_gate.reached()
        (registration,) = self.oracle.wait_for(1)
        probe = self.record(registration)
        self.wait_status(task, "the probe in status", lambda t: self.item_for(t.get("survivors"), probe))
        brief = self.ctl("status", task, "--json", "--brief")
        self.assertEqual(brief.returncode, 0, (brief.stdout, brief.stderr))
        self.assertNotIn("survivors", json.loads(brief.stdout)["task"])
        text = self.ctl("status", task)
        self.assertEqual(text.returncode, 0)
        self.assertNotIn("sampled_ancestry", text.stdout)
        self.agent_gate.release()
        self.terminal(task)
        self.oracle.release_all()
        self.assert_all_exit()

    def test_closing_the_oracle_makes_every_probe_exit_without_a_command(self):
        task = self.start("read,init,doublefork:,setsid_descendant,gate:a,text,result,eofwait,exit:0")
        self.agent_gate.reached()
        registrations = self.oracle.wait_for(3)
        for registration in registrations:
            if registration["role"] != "df-mid":
                self.record(registration, reparent_ok=True)
        self.assertEqual(len(self.alive_probes()), 2)
        self.oracle.close()
        self.assert_all_exit()
        self.agent_gate.release()
        finished = self.terminal(task)
        if "survivors" in finished:
            self.assert_report(finished["survivors"], finished["status"])
            self.assertEqual(finished["survivors"]["state"], "unknown")


class PsEvidence(unittest.TestCase):
    """Only a definite answer from `ps` is evidence about a process."""

    def answer(self, returncode, stdout="", stderr=""):
        from unittest import mock

        done = subprocess.CompletedProcess(["ps"], returncode, stdout, stderr)
        return mock.patch("subprocess.run", return_value=done)

    def test_a_missing_process_is_positive_exit_evidence(self):
        with self.answer(1):
            self.assertIsNone(ps_row(1234))

    def test_an_undecidable_answer_is_not_exit_evidence(self):
        for done in ((2, "", "ps: error"), (0, "", ""), (1, "garbage", "")):
            with self.subTest(done=done), self.answer(*done):
                with self.assertRaises(AssertionError):
                    ps_row(1234)


if __name__ == "__main__":
    unittest.main()
