"""Regression checks for the isolated concurrent-run diagnostics."""

import contextlib
import json
import os
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import concurrent_run_support as diagnostic
import test_ctl_concurrent_run as fixture


class DiagnosticTests(unittest.TestCase):
    def test_stage_and_identity_require_the_expected_evidence(self):
        for state, phase, facts, owner, process, child, accepted, expected in [
            ("reserved", 0, False, None, None, None, False, "T0"),
            ("claimed", 1, False, "owner", "process", None, False, "T1"),
            ("spawned", 2, True, "owner", "process", "child", False, "T2_or_later"),
            ("spawned", 3, True, "owner", "process", "child", True, "T2_or_later"),
            ("spawned", 2, False, "owner", "process", "child", False, "unclassified"),
            ("not_started", 1, False, None, None, None, False, "not_started"),
            ("reserved", 0, True, None, None, None, False, "unclassified"),
            ("reserved", 0, False, "owner", "process", None, False, "unclassified"),
            ("claimed", 1, False, None, None, None, False, "unclassified"),
            ("claimed", 1, False, "owner", "process", "child", False, "unclassified"),
            ("claimed", 1, True, "owner", "process", None, False, "unclassified"),
            ("claimed", 0, False, "owner", "process", None, False, "unclassified"),
        ]:
            self.assertEqual(diagnostic.stage(state, phase, facts, owner, process, child, accepted), expected)
        raw = "123:1700000000:456:boot-id"
        self.assertEqual(diagnostic.association(123, 1700000000, raw), "pid_and_start_second")
        self.assertEqual(diagnostic.association(123, None, raw), "pid_only")
        self.assertIsNone(diagnostic.association(123, 1700000001, raw))
        self.assertIsNone(diagnostic.association(124, None, raw))

    def test_missing_store_and_failed_ps_are_unavailable(self):
        with mock.patch.object(diagnostic, "ps_listing", side_effect=OSError):
            self.assertIsNone(diagnostic.baseline("/fixture/nonexistent"))
            result = diagnostic.snapshot("/fixture/nonexistent", set(), set(), [], "/fixture/ctl")
        self.assertEqual(result["store"], "unavailable")
        self.assertEqual(result["owners"], "unavailable")

    def test_assertion_survives_diagnostic_failure_and_cleanup_guards_argv(self):
        case = fixture.ConcurrentRunTests(
            "test_eight_concurrent_runs_on_an_initialized_root_are_never_unknown_and_leave_no_owner")
        case.base = "/fixture"
        case.fixture_roots, case.recorded, case.children = set(), {}, []
        case.expected_binary = "/fixture/ctl"
        case.start = mock.Mock()
        case.finish = mock.Mock(return_value=mock.Mock(returncode=0))
        case.classify = mock.Mock(side_effect=["started:initial", "unknown"])
        case.completed = mock.Mock()
        case.inspect = mock.Mock(return_value={"reason": "compatible"})
        case.wait_for_no_owner = mock.Mock(return_value=[])
        case.launch_round = mock.Mock(return_value=([mock.Mock(returncode=3)], [0.1]))
        root = "/fixture/state-concurrent"
        argv = "/fixture/bin __task-owner " + root
        with (mock.patch.object(fixture, "make_private"),
              mock.patch.object(fixture, "owners_of", return_value=[(123, argv)]),
              mock.patch.object(diagnostic, "snapshot", side_effect=OSError),
              mock.patch.object(diagnostic, "baseline", return_value=set()),
              mock.patch.object(os, "kill") as kill):
            with self.assertRaisesRegex(AssertionError, "unknown launch outcomes"):
                case.test_eight_concurrent_runs_on_an_initialized_root_are_never_unknown_and_leave_no_owner()
            with mock.patch.object(fixture, "owners_of",
                                   side_effect=[OSError(), [(123, argv + " changed")]]):
                case.reap_recorded()
            kill.assert_not_called()
            with mock.patch.object(fixture, "owners_of", return_value=[(123, argv)]):
                case.reap_recorded()
            kill.assert_called_once_with(123, fixture.signal.SIGKILL)

    def test_waiters_join_before_timeout_is_propagated(self):
        case = fixture.ConcurrentRunTests()
        case.children = []
        case.fixture_roots = set()
        case.expected_binary = None
        calls = []

        def observe(child, launched):
            calls.append(child)
            if len(calls) == 1:
                raise subprocess.TimeoutExpired("fixture", 90)
            return object(), 0.1

        case.observe = observe
        with mock.patch.object(fixture.subprocess, "Popen", side_effect=[mock.Mock() for _ in range(fixture.RUNS)]):
            case.environment = mock.Mock(return_value={})
            case.work = "/fixture"
            with mock.patch.object(fixture, "binary", return_value="/fixture/ctl"):
                with self.assertRaises(subprocess.TimeoutExpired):
                    case.launch_round("/fixture", 0)
        self.assertEqual(len(calls), fixture.RUNS)
        self.assertEqual(len(case.children), fixture.RUNS)

    def test_timed_out_cli_remains_visible_in_later_round_snapshot(self):
        case = fixture.ConcurrentRunTests()
        case.children, case.fixture_roots, case.expected_binary = [], set(), None
        case.work = "/fixture"
        case.environment = mock.Mock(return_value={})
        handles = [mock.Mock(pid=100 + i) for i in range(2 * fixture.RUNS)]
        for handle in handles:
            handle.poll.return_value = 0
        handles[0].poll.return_value = None

        def observe(child, launched):
            if child is handles[0]:
                raise subprocess.TimeoutExpired("fixture", 90)
            return object(), 0.1

        case.observe = observe
        with (mock.patch.object(fixture, "binary", return_value="/fixture/ctl"),
              mock.patch.object(fixture.subprocess, "Popen", side_effect=handles),
              mock.patch.object(diagnostic, "read_rows", return_value=([], False)),
              mock.patch.object(diagnostic, "ps_listing", return_value=[])):
            with self.assertRaises(subprocess.TimeoutExpired):
                case.launch_round("/fixture/state", 0)
            case.launch_round("/fixture/state", 1)
            result = diagnostic.snapshot("/fixture/state", set(), set(), case.children, case.expected_binary)
        self.assertEqual(len(case.children), 2 * fixture.RUNS)
        self.assertEqual(result["running_cli_pids"], [handles[0].pid])

    def test_owner_scan_checks_complete_command_with_spaces(self):
        binary = "/fixture/bin/harflow-ctl"
        root = "/fixture/state with spaces"
        expected = f"{binary} __task-owner {root}"
        listing = (f"123 {expected}\n124 /other/ctl __task-owner {root}\n"
                   f"125 {expected} extra\n126 {binary} __task-owner {root}-other\n"
                   f"127 {binary} __task-writer {root}\n")
        with mock.patch.object(diagnostic.subprocess, "run", return_value=mock.Mock(stdout=listing)):
            self.assertEqual(diagnostic.ps_listing(root, binary), [(123, expected)])

    def test_absent_ps_output_is_unavailable(self):
        with mock.patch.object(diagnostic.subprocess, "run", return_value=mock.Mock(stdout="")):
            result = diagnostic.snapshot("/fixture/nonexistent", set(), set(), [], "/fixture/ctl")
        self.assertEqual(result["owners"], "unavailable")

    def test_unknown_refusal_codes_are_bounded_and_validated(self):
        case = fixture.ConcurrentRunTests()
        for code, expected in [("launch_refused", "launch_refused"), ("x" * 65, "unavailable"),
                               ("prompt text", "unavailable"), (None, "unavailable")]:
            done = subprocess.CompletedProcess([], 1, json.dumps({"error": {"code": code}}), "ignored")
            self.assertEqual(case.error_code(done), expected)
        self.assertEqual(case.error_code(subprocess.CompletedProcess([], 3, "not json")), "unavailable")

    def test_retained_cause_accepts_only_known_bounded_records(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "private-payload" / "generation" / "task" / "attempt"
            path.mkdir(parents=True)
            cause = path / "owner-retained.cause"
            read = lambda: diagnostic.retained_cause(root, "generation", "task", "attempt")
            self.assertEqual(read(), "none recorded")
            cause.write_text("harflow-owner-retained-cause v1\nphase: tick\nkind: io\n"
                             "errno: 5\nsource: claim\nend\n", encoding="ascii")
            self.assertEqual(read(), {"phase": "tick", "kind": "io", "errno": "5", "source": "claim"})
            for content in ["unrecognized", "x" * 513,
                            "harflow-owner-retained-cause v1\nphase: tick\nkind: io\n"
                            "errno: 5\nsource: private_output\nend\n"]:
                cause.write_text(content, encoding="ascii")
                self.assertIn(read(), ("unrecognized", "unavailable"))
            self.assertEqual(diagnostic.retained_cause(root, "../generation", "task", "attempt"), "unavailable")

    def test_startup_causes_require_a_known_step_and_preserve_writer_source(self):
        steps = {
            "writer_attach", "writer_ready", "intent_upload", "raw_ready",
            "backend_preparation", "child_spawn", "not_started", "spawn_publication",
            "initial_input", "started_reply",
        }
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "private-payload" / "generation" / "task" / "attempt"
            path.mkdir(parents=True)
            cause = path / "owner-retained.cause"
            read = lambda: diagnostic.retained_cause(root, "generation", "task", "attempt")
            base = "phase: start\nkind: poisoned\nerrno: -\nsource: ack_send\n"
            for step in steps:
                cause.write_text(
                    f"harflow-owner-retained-cause v2\n{base}startup_step: {step}\nend\n",
                    encoding="ascii",
                )
                self.assertEqual(read(), {
                    "phase": "start", "kind": "poisoned", "errno": "-",
                    "source": "ack_send", "startup_step": step,
                })

    def test_retained_cause_rejects_mixed_versions_and_untrusted_fields(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "private-payload" / "generation" / "task" / "attempt"
            path.mkdir(parents=True)
            cause = path / "owner-retained.cause"
            read = lambda: diagnostic.retained_cause(root, "generation", "task", "attempt")
            base = "phase: start\nkind: io\nerrno: -\nsource: -\n"
            v1 = "harflow-owner-retained-cause v1\n"
            v2 = "harflow-owner-retained-cause v2\n"
            step = "startup_step: raw_ready\n"
            for record in (
                v1 + base + step + "end\n",
                v2 + base + "end\n",
                v2 + base + "startup_step: private_prompt\nend\n",
                v2 + base.replace("start", "tick") + step + "end\n",
                v2 + base.replace("start", "settle_writer") + step + "end\n",
                v2 + base + step + step + "end\n",
                v2 + base.replace("source: -", "source: private_output") + step + "end\n",
                v2 + base.replace("errno: -", "errno: 12345678901") + step + "end\n",
                v2 + base + step + "end\n" + "x" * 513,
            ):
                cause.write_text(record, encoding="ascii")
                self.assertIn(read(), ("unrecognized", "unavailable"))
            cause.write_bytes(v2.encode("ascii") + base.encode("ascii") + b"\xff\nend\n")
            self.assertIn(read(), ("unrecognized", "unavailable"))

    def test_output_truncation_prioritizes_nonbaseline_records(self):
        evidence = {"point_in_time": True, "records": [
            {"cohort": "baseline", "task": "b" * 150},
            {"cohort": "new_unattributed", "task": "n" * 70},
        ]}
        with mock.patch.object(diagnostic, "TEXT_LIMIT", 250):
            output = diagnostic.format_evidence(evidence)
        result = json.loads(output.removeprefix("concurrent fixture snapshot "))
        self.assertTrue(result["output_truncated"])
        self.assertEqual([row["cohort"] for row in result["records"]], ["new_unattributed"])

    def test_ps_start_is_interpreted_as_utc(self):
        result = mock.Mock(stdout="123 Tue Nov 14 22:13:20 2023\n")
        with mock.patch.object(diagnostic.subprocess, "run", return_value=result) as run:
            self.assertEqual(diagnostic.ps_starts([123]), {123: 1700000000})
        self.assertEqual(run.call_args.kwargs["env"]["TZ"], "UTC")

    def test_timeout_retains_original_failure_after_failed_diagnostics(self):
        case = fixture.ConcurrentRunTests()
        case.base = "/fixture"
        case.fixture_roots, case.recorded, case.children = set(), {}, []
        case.expected_binary = "/fixture/ctl"
        case.start = mock.Mock()
        case.finish = mock.Mock(return_value=mock.Mock(returncode=0))
        case.classify = mock.Mock(return_value="started:initial")
        case.completed = mock.Mock()
        case.inspect = mock.Mock(return_value={"reason": "compatible"})
        case.wait_for_no_owner = mock.Mock(return_value=[])
        failure = subprocess.TimeoutExpired("fixture", 90)
        case.launch_round = mock.Mock(side_effect=failure)
        case.collect_owners = mock.Mock()
        with (mock.patch.object(fixture, "make_private"),
              mock.patch.object(diagnostic, "baseline", return_value=set()),
              mock.patch.object(diagnostic, "snapshot", side_effect=OSError) as snapshot):
            with self.assertRaises(subprocess.TimeoutExpired) as caught:
                case.test_eight_concurrent_runs_on_an_initialized_root_are_never_unknown_and_leave_no_owner()
        self.assertIs(caught.exception, failure)
        self.assertEqual(snapshot.call_count, 2)
        self.assertEqual(case.collect_owners.call_count, 2)

    def test_timeout_evidence_includes_other_waiter_results(self):
        case = fixture.ConcurrentRunTests()
        case.base = "/fixture"
        case.fixture_roots = set()
        started = subprocess.CompletedProcess([], 0, '{"result":{"task_id":"task123"}}')
        refused = subprocess.CompletedProcess([], 1, '{"error":{"code":"launch_refused"}}')
        case.start = mock.Mock()
        case.finish = mock.Mock(return_value=started)
        case.completed = mock.Mock()
        case.inspect = mock.Mock(return_value={"reason": "compatible"})
        case.wait_for_no_owner = mock.Mock(return_value=[])
        case.collect_owners = mock.Mock()
        case.evidence = mock.Mock()
        failure = subprocess.TimeoutExpired("fixture", 90)

        def launch_round(root, round_):
            case.round_observations = [(0, started, 0.4), (2, refused, 0.7)]
            raise failure

        case.launch_round = launch_round
        with (mock.patch.object(fixture, "make_private"),
              mock.patch.object(diagnostic, "baseline", return_value=set())):
            with self.assertRaises(subprocess.TimeoutExpired) as caught:
                case.test_eight_concurrent_runs_on_an_initialized_root_are_never_unknown_and_leave_no_owner()
        self.assertIs(caught.exception, failure)
        args = case.evidence.call_args.args
        self.assertEqual(args[2], ["task123"])
        self.assertEqual(args[3], [{"index": 0, "seconds": 0.4, "outcome": "started:task123"},
                                   {"index": 2, "seconds": 0.7, "outcome": "unknown"}])
        self.assertEqual(args[4], [{"index": 2, "code": "launch_refused"}])


@unittest.skipUnless(fixture.SUPPORTED, "fixture initialization requires macOS arm64")
class CopiedStoreTests(unittest.TestCase):
    def test_real_schema_snapshot_after_owner_exit(self):
        case = fixture.ConcurrentRunTests(
            "test_eight_concurrent_runs_on_an_initialized_root_are_never_unknown_and_leave_no_owner")
        case.setUp()
        try:
            root = os.path.join(case.base, "state-copy-source")
            case.fixture_roots.add(root)
            fixture.make_private(root)
            done = case.finish(case.start(root, 901))
            outcome = case.classify(done)
            case.assertTrue(outcome.startswith("started:"), "fixture did not start")
            task = outcome.split(":", 1)[1]
            case.completed(task, root)
            case.assertEqual(case.wait_for_no_owner(root), [])
            copy = os.path.join(case.base, "private-copy")
            os.mkdir(copy)
            source_uri = (Path(root) / "store.sqlite3").as_uri() + "?mode=ro"
            with contextlib.closing(sqlite3.connect(source_uri, uri=True, timeout=1)) as source:
                with contextlib.closing(sqlite3.connect(os.path.join(copy, "store.sqlite3"))) as dest:
                    source.backup(dest)
            with contextlib.closing(sqlite3.connect(os.path.join(copy, "store.sqlite3"))) as db:
                for state, phase, expected in [
                    ("reserved", 0, "T0"), ("claimed", 1, "T1"),
                    ("spawned", 3, "T2_or_later"), ("not_started", 1, "not_started"),
                ]:
                    if phase < 2 and state != "not_started":
                        db.execute("UPDATE task_facts SET id='fixture-hidden' WHERE id=?", (task,))
                        db.execute("UPDATE lifecycle_acceptance SET task='fixture-hidden' WHERE task=?", (task,))
                    db.execute("UPDATE launch_attempts SET state=? WHERE name=?", (state, task))
                    db.execute("UPDATE ownership_records SET phase=?,owner=?,owner_process=?,child=? "
                               "WHERE attempt=(SELECT attempt FROM lifecycle_records WHERE task=?)",
                               (phase, None if phase == 0 else "fixture-owner",
                                None if phase == 0 else "123:1700000000:456:boot-id",
                                "456:1700000000:123:boot-id" if phase >= 2 else None, task))
                    db.commit()
                    with (mock.patch.object(diagnostic, "ps_listing", return_value=[(123, "owner"), (124, "other")]),
                          mock.patch.object(diagnostic, "ps_starts", return_value={123: 1700000000})):
                        result = diagnostic.snapshot(copy, set(), {task}, [], case.expected_binary)
                    row = next(row for row in result["records"] if row["task"] == task)
                    self.assertEqual(row["stage"], expected)
                    self.assertEqual(row["cohort"], "started")
                    self.assertEqual(row["cause"], "none recorded")
                    if phase == 0:
                        self.assertEqual(result["owners"][0]["claims"], [])
                        self.assertEqual(result["owners"][0]["claim_status"],
                                         "no_matching_durable_owner_claim_in_snapshot")
                    else:
                        self.assertEqual(result["owners"][0]["claims"],
                                         [{"task": task, "match": "pid_and_start_second"}])
                    self.assertEqual(result["owners"][1]["claim_status"],
                                     "no_matching_durable_owner_claim_in_snapshot")
                    db.execute("UPDATE task_facts SET id=? WHERE id='fixture-hidden'", (task,))
                    db.execute("UPDATE lifecycle_acceptance SET task=? WHERE task='fixture-hidden'", (task,))
                    db.commit()
                with mock.patch.object(diagnostic, "ps_listing", return_value=[]):
                    self.assertEqual(diagnostic.snapshot(copy, {task}, set(), [], case.expected_binary)["records"][0]["cohort"],
                                     "baseline")
                    self.assertEqual(diagnostic.snapshot(copy, set(), set(), [], case.expected_binary)["records"][0]["cohort"],
                                     "new_unattributed")
                with mock.patch.object(diagnostic, "ROW_LIMIT", 0):
                    self.assertIsNone(diagnostic.baseline(copy))
                with mock.patch.object(diagnostic, "ps_listing", side_effect=OSError):
                    result = diagnostic.snapshot(copy, None, set(), [], case.expected_binary)
                self.assertEqual(result["owners"], "unavailable")
                self.assertEqual(result["records"][0]["cohort"], "unknown")
                self.assertIn(task, diagnostic.baseline(copy))
        finally:
            case.collect_owners(root)
            case.doCleanups()


if __name__ == "__main__":
    unittest.main()
