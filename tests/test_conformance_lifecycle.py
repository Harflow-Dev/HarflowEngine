"""Runs the vendored lifecycle conformance against the freshly built harflow-ctl.

Information only: the run supplies no independent release identity, so the report is never
acceptance eligible. macOS arm64 only.
"""

import hashlib
import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

import conformance_run_support as support
from binary_support import pinned_binary

SUPPORTED = sys.platform == "darwin" and platform.machine() == "arm64"


def select_binary():
    """An explicit pin must resolve (a bad value fails); otherwise follow ctl_support's lane rules."""
    if "HARFLOW_ENGINE_BIN" in os.environ:
        return pinned_binary("HARFLOW_ENGINE_BIN")
    import ctl_support
    return ctl_support.binary()


@unittest.skipUnless(SUPPORTED, "lifecycle conformance observer requires macOS arm64")
class LifecycleConformanceTests(unittest.TestCase):
    def test_lifecycle_cases_pass(self):
        if any(character.isspace() for character in sys.executable):
            self.skipTest("the harness needs an interpreter path without whitespace")
        binary = select_binary()
        root = support.make_temp_root()
        if len(root.encode()) > support.MAX_ROOT_BYTES:
            shutil.rmtree(root, ignore_errors=True)
            self.skipTest(f"temp root {root} exceeds {support.MAX_ROOT_BYTES} bytes")
        output = Path(root) / "out"
        provenance = json.loads(support.PROVENANCE.read_text(encoding="utf-8"))
        command = support.harness_command(
            sys.executable, binary, hashlib.sha256(Path(binary).read_bytes()).hexdigest(),
            provenance["product_version"], support.MANIFEST,
            provenance["contracts"]["manifest_sha256"], output,
        )
        try:
            result = support.run_bounded(
                command, support.TESTS, support.harness_environment(os.environ, root), root
            )
            self.assert_report(result, output, root)
        except BaseException:
            print(f"conformance output kept at {root}", file=sys.stderr)
            raise
        shutil.rmtree(root, ignore_errors=True)

    def assert_report(self, result, output, root):
        diagnostics = support.describe(result, root)
        self.assertFalse(result["abnormal"], diagnostics)
        self.assertEqual(result["returncode"], 0, diagnostics)
        report = json.loads((output / "report.json").read_text(encoding="utf-8"))
        failed = [
            (case.get("name"), case.get("status"))
            for case in report["cases"] if case.get("status") != "passed"
        ]
        self.assertTrue(report["complete"] and report["all_passed"], f"{failed}\n{diagnostics}")
        self.assertEqual([case["name"] for case in report["cases"]], list(support.CASE_NAMES))
        self.assertIs(report["acceptance_eligible"], False)
        self.assertEqual(report["seam"], "path-fake")
        self.assertEqual(report["extra_env_keys"], [])
        self.assertEqual(report["failed"] + report["blocked"], [])


SLEEP = "import time; time.sleep(30)"
READY = """
import signal, sys, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
open(sys.argv[2], "w").write("ready")
time.sleep(30)
"""
STUB = """
import subprocess, sys, time
root, marker = sys.argv[1], sys.argv[2]
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(120)", root], start_new_session=True)
open(marker, "w").write(str(child.pid))
time.sleep(120)
"""


class RunBoundedTests(unittest.TestCase):
    def setUp(self):
        self.root = support.make_temp_root()
        self.addCleanup(shutil.rmtree, self.root, True)

    def spawn_ready(self, *extra):
        """Start a SIGTERM-ignoring child carrying the extra argv; return it once ready."""
        marker = Path(self.root) / f"ready.{len(extra)}.{time.monotonic_ns()}"
        child = subprocess.Popen([sys.executable, "-c", READY, *extra[:1], str(marker)])
        self.addCleanup(lambda: (child.kill(), child.wait()))
        deadline = time.monotonic() + 10
        while not marker.exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertTrue(marker.exists(), "child did not become ready")
        return child

    def test_timeout_kills_group_and_separate_session_child(self):
        marker = Path(self.root) / "child.pid"
        result = support.run_bounded(
            [sys.executable, "-c", STUB, self.root, str(marker)], self.root, dict(os.environ),
            self.root, timeout=3, term_grace=1, survivor_grace=1,
        )
        self.assertEqual(result["abnormal"], "timeout")
        pid = int(marker.read_text())
        self.assertEqual([item[0] for item in result["survivors"]], [pid])
        self.assertIn(self.root, result["survivors"][0][1])
        deadline = time.monotonic() + 5
        while support._alive(pid) and time.monotonic() < deadline:
            time.sleep(0.1)
        self.assertFalse(support._alive(pid))

    def test_unrelated_process_is_not_signalled(self):
        bystander = subprocess.Popen([sys.executable, "-c", SLEEP])
        self.addCleanup(lambda: (bystander.kill(), bystander.wait()))
        result = support.run_bounded(
            [sys.executable, "-c", SLEEP], self.root, dict(os.environ),
            self.root, timeout=1, term_grace=1, survivor_grace=1,
        )
        self.assertEqual(result["abnormal"], "timeout")
        self.assertIsNone(bystander.poll())
        self.assertEqual(result["survivors"], [])

    def test_failure_returns_diagnostics(self):
        result = support.run_bounded(
            [sys.executable, "-c", "import sys; print('out'); sys.stderr.write('err'); sys.exit(3)"],
            self.root, dict(os.environ), self.root, timeout=10,
        )
        self.assertEqual(result["returncode"], 3)
        self.assertIn("out", result["stdout_tail"])
        self.assertIn("err", result["stderr_tail"])
        self.assertIn("exit=3", support.describe(result, self.root))

    def test_harness_environment_is_scrubbed_and_bytecode_redirected(self):
        environment = support.harness_environment(
            {"HARFLOW_STATE_ROOT": "/x", "HARFLOW_TASK_ID": "t", "KEEP": "1"}, self.root
        )
        self.assertNotIn("HARFLOW_STATE_ROOT", environment)
        self.assertNotIn("HARFLOW_TASK_ID", environment)
        self.assertEqual(environment["KEEP"], "1")
        self.assertTrue(environment["PYTHONPYCACHEPREFIX"].startswith(self.root))
        self.assertEqual(environment["PYTHONDONTWRITEBYTECODE"], "1")

    def test_temp_root_is_short_on_macos(self):
        if sys.platform != "darwin":
            self.skipTest("the length bound applies to macOS")
        self.assertLessEqual(len(self.root.encode()), support.MAX_ROOT_BYTES)

    def test_temp_parent_by_platform(self):
        self.assertEqual(support.temp_parent("darwin"), "/private/tmp")
        self.assertEqual(support.temp_parent("linux"), tempfile.gettempdir())

    def test_root_match_is_a_path_boundary(self):
        root = "/private/tmp/hfp30.abc"
        for command in (f"py {root}/x", f"py --root={root}", f"py {root}", f"py '{root}'"):
            self.assertTrue(support.mentions_root(command, root), command)
        for command in (f"py {root}-other/x", f"py {root}x", f"py /x{root}/y",
                        "py /private/tmp/hfp30.abd/x", "echo mentions /private/tmp only"):
            self.assertFalse(support.mentions_root(command, root), command)

    def test_sibling_prefix_and_unrelated_paths_are_not_signalled(self):
        sibling = self.root + "-other"
        bystanders = [
            subprocess.Popen([sys.executable, "-c", SLEEP, sibling]),
            subprocess.Popen([sys.executable, "-c", SLEEP, "/private/tmp/other"]),
        ]
        for bystander in bystanders:
            self.addCleanup(lambda b=bystander: (b.kill(), b.wait()))
        result = support.run_bounded(
            [sys.executable, "-c", SLEEP], self.root, dict(os.environ),
            self.root, timeout=1, term_grace=1, survivor_grace=1,
        )
        self.assertEqual(result["survivors"], [])
        self.assertTrue(all(bystander.poll() is None for bystander in bystanders))

    def test_sigkill_skips_a_pid_whose_command_changed(self):
        child = self.spawn_ready(self.root)
        original = support.find_survivors
        calls = []

        def changed(root):
            calls.append(1)
            found = original(root)
            return found if len(calls) == 1 else [(pid, command + " changed") for pid, command in found]

        support.find_survivors = changed
        self.addCleanup(setattr, support, "find_survivors", original)
        report = support.reap_survivors(self.root, grace=0.5)
        self.assertEqual([pid for pid, _ in report["found"]], [child.pid])
        self.assertIsNone(child.poll())
        self.assertEqual(report["still_alive"], [child.pid])

    def test_group_signal_permission_error_is_reported(self):
        original = os.killpg

        def denied(pid, sig):
            raise PermissionError(1, "Operation not permitted")

        os.killpg = denied
        self.addCleanup(setattr, os, "killpg", original)
        errors = []

        class Fake:
            pid = 1

        support._signal_group(Fake, signal.SIGTERM, errors)
        self.assertEqual(len(errors), 1)
        self.assertIn("group signal", errors[0])

    def test_failed_liveness_observation_counts_as_alive(self):
        child = self.spawn_ready(self.root)
        original = subprocess.run

        def failing(*args, **kwargs):
            return subprocess.CompletedProcess(args, 1, "", "")

        support.subprocess.run = failing
        self.addCleanup(setattr, support.subprocess, "run", original)
        errors = []
        self.assertTrue(support._alive(child.pid, errors))
        self.assertIn("unknown", errors[0])

    def test_scan_failure_is_reported_not_raised(self):
        original = support.find_survivors

        def broken(root):
            raise OSError("ps unavailable")

        support.find_survivors = broken
        self.addCleanup(setattr, support, "find_survivors", original)
        report = support.reap_survivors(self.root, grace=0.1)
        self.assertEqual(report["found"], [])
        self.assertIn("survivor scan failed", report["errors"][0])


class BinarySelectionTests(unittest.TestCase):
    def test_invalid_pin_fails_instead_of_skipping(self):
        previous = os.environ.get("HARFLOW_ENGINE_BIN")
        os.environ["HARFLOW_ENGINE_BIN"] = "/nonexistent/harflow-ctl"
        try:
            with self.assertRaises(RuntimeError):
                select_binary()
        finally:
            if previous is None:
                del os.environ["HARFLOW_ENGINE_BIN"]
            else:
                os.environ["HARFLOW_ENGINE_BIN"] = previous


if __name__ == "__main__":
    unittest.main()
