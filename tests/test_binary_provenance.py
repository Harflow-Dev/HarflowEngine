"""Release binary selection and subprocess provenance without building Rust binaries."""

import ast
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import binary_support
import ctl_support
import seed_support
from ctl_support import CtlCase
from reads_support import ReadsCase
from seed_support import SeedCase


class BinaryProvenanceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="harflow-binary-provenance-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.ctl = self.executable("ctl")
        self.seed = self.executable("seed")

    def executable(self, name):
        path = self.root / name
        path.write_text("#!/usr/bin/env python3\nimport json, os, sys\n"
                        "print(json.dumps({'argv': sys.argv[1:], 'path': os.environ.get('PATH')}))\n",
                        encoding="utf-8")
        path.chmod(0o755)
        return path

    def env(self, **values):
        patcher = patch.dict(os.environ, values, clear=True)
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_pins_are_absolute_regular_executable_and_resolve_aliases(self):
        alias = self.root / "ctl-alias"
        alias.symlink_to(self.ctl)
        self.env(HF_RELEASE_CTL=str(alias))
        self.assertEqual(binary_support.pinned_binary("HF_RELEASE_CTL"), self.ctl.resolve())

    def test_empty_relative_missing_directory_and_non_executable_pins_refuse(self):
        cases = ("", "relative", str(self.root / "missing"), str(self.root))
        for value in cases:
            with self.subTest(value=value), patch.dict(os.environ, {"HF_RELEASE_CTL": value}, clear=True):
                with self.assertRaises(RuntimeError):
                    binary_support.pinned_binary("HF_RELEASE_CTL")

    def test_lane_requires_ctl_and_seed_pins_independently(self):
        for key in ("HF_RELEASE_CTL", "HF_RELEASE_SEED"):
            with self.subTest(key=key), patch.dict(os.environ, {"HF_S2_LANE": "1"}, clear=True):
                with self.assertRaisesRegex(RuntimeError, key):
                    binary_support.pinned_binary(key)

    def test_release_pins_bypass_a_previously_cached_debug_binary_and_can_transition(self):
        previous = ctl_support._binary
        ctl_support._binary = self.root / "cached-debug"
        self.addCleanup(setattr, ctl_support, "_binary", previous)
        self.env(HF_RELEASE_CTL=str(self.ctl))
        self.assertEqual(ctl_support.binary(), self.ctl.resolve())
        self.env(HF_RELEASE_CTL="")
        with self.assertRaises(RuntimeError):
            ctl_support.binary()

    def test_unpinned_selection_uses_cached_debug_and_explicit_debug_is_available(self):
        cached = self.root / "debug"
        previous = ctl_support._binary
        ctl_support._binary = cached
        self.addCleanup(setattr, ctl_support, "_binary", previous)
        self.env()
        self.assertEqual(ctl_support.binary(), cached)
        self.assertEqual(ctl_support.debug_binary(), cached)
        self.env(HF_S2_LANE="1", HF_RELEASE_CTL=str(self.ctl))
        self.assertEqual(ctl_support.binary(), self.ctl.resolve())
        self.assertEqual(ctl_support.debug_binary(), cached)
        self.assertEqual(binary_support.pinned_binary("HF_RELEASE_CTL"), self.ctl.resolve())

    def test_empty_b6_legacy_value_is_ignored_outside_the_qualification_lane(self):
        previous = ctl_support._binary
        cached = self.root / "debug"
        ctl_support._binary = cached
        self.addCleanup(setattr, ctl_support, "_binary", previous)
        with patch.dict(os.environ, {"HARFLOW_B6_CTL_BIN": ""}, clear=True):
            self.assertEqual(ctl_support.recovery_binary(), cached)

    def test_debug_method_route_restores_instance_selector_when_the_test_raises(self):
        original = object()

        class Case:
            ctl_binary_selector = original

            @ctl_support.debug_ctl
            def fail(self):
                raise ValueError("expected test failure")

        case = Case()
        with patch.object(ctl_support, "debug_binary", return_value=self.ctl):
            with self.assertRaisesRegex(ValueError, "expected test failure"):
                case.fail()
        self.assertIs(case.ctl_binary_selector, original)

    def test_ctl_and_reads_cases_execute_the_selected_pin_and_forward_argv(self):
        class Case(CtlCase):
            pass

        case = Case("runTest")
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.ctl_binary_selector = lambda: self.ctl
        done = case.ctl("version-info", "--json")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(json.loads(done.stdout)["argv"], ["version-info", "--json"])

        class ReadCase(ReadsCase):
            pass

        read_case = ReadCase("runTest")
        self.addCleanup(read_case.doCleanups)
        read_case.setUp()
        read_case.ctl_binary_selector = lambda: self.ctl
        done = read_case.read("task-list-page", "--json")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(json.loads(done.stdout)["argv"], ["task-list-page", "--json"])

    def test_seed_child_keeps_its_path_only_environment_and_forwards_arguments(self):
        previous = seed_support._binary
        seed_support._binary = None
        self.addCleanup(setattr, seed_support, "_binary", previous)
        with patch.dict(os.environ, {"HF_RELEASE_SEED": str(self.seed)}, clear=True):
            done = SeedCase("runTest").call("initialize_empty", root=str(self.root / "state"))
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(json.loads(done.stdout.decode()), {
            "argv": ["initialize_empty", "--root", str(self.root / "state")],
            "path": "/usr/bin:/bin",
        })
        self.assertEqual(seed_support.ENVIRONMENT, {"PATH": "/usr/bin:/bin"})

    def test_b6_legacy_pin_is_per_instance_compatible_but_conflicts_with_release_pin(self):
        other = self.executable("other")
        with patch.dict(os.environ, {"HARFLOW_B6_CTL_BIN": str(self.ctl)}, clear=True):
            self.assertEqual(ctl_support.recovery_binary(), self.ctl.resolve())
        with patch.dict(os.environ, {"HF_RELEASE_CTL": str(self.ctl),
                                     "HARFLOW_B6_CTL_BIN": str(other)}, clear=True):
            with self.assertRaisesRegex(RuntimeError, "conflicts"):
                ctl_support.recovery_binary()

    def test_lane_requires_release_pin_even_when_b6_legacy_pin_is_present(self):
        with patch.dict(os.environ, {"HF_S2_LANE": "1", "HARFLOW_B6_CTL_BIN": str(self.ctl)}, clear=True):
            with self.assertRaisesRegex(RuntimeError, "HF_RELEASE_CTL"):
                ctl_support.recovery_binary()

    def test_empty_legacy_pin_refuses(self):
        with patch.dict(os.environ, {"HF_S2_LANE": "1", "HF_RELEASE_CTL": str(self.ctl),
                                     "HARFLOW_B6_CTL_BIN": ""}, clear=True):
            with self.assertRaises(RuntimeError):
                ctl_support.recovery_binary()

    def test_only_the_approved_seam_methods_are_routed_to_debug(self):
        expected = {
            "test_ctl_pending_gate.py": {
                "SeamTests": {
                    "test_the_namespace_bounds_are_reached_through_the_seam",
                    "test_the_read_budget_bounds_a_page_and_the_caller_check",
                    "test_an_exhausted_budget_in_the_record_check_is_undecidable",
                },
            },
            "test_ctl_statistics_cursor.py": {
                "BudgetTests": {
                    "test_an_expired_budget_leaves_a_fresh_read_unavailable_and_exit_zero",
                    "test_an_expired_budget_expires_a_cursor_walk_and_is_never_a_busy_store",
                    "test_a_budget_that_is_not_a_number_or_is_ample_changes_nothing",
                },
            },
            "test_ctl_statistics_deadline.py": {
                "NoProgressTests": {
                    "test_a_budget_spent_before_any_row_is_unavailable_with_its_own_message",
                    "test_a_cursor_walk_is_expired_when_no_row_was_read",
                },
                "PreparingTests": {
                    "test_no_row_read_is_unavailable_with_its_own_message",
                    "test_a_budget_that_runs_out_after_n_rows_leaves_the_page_preparing_with_their_failures",
                    "test_the_failure_lists_are_exactly_the_first_rows_failures_in_id_order",
                    "test_a_scan_that_has_read_every_row_and_reached_its_end_is_not_cut",
                    "test_a_cursor_walk_is_expired_at_every_n",
                    "test_a_scan_without_failures_is_preparing_with_no_diagnostics",
                    "test_the_failure_list_stops_at_sixteen",
                    "test_a_budget_value_that_overflows_the_clock_is_not_a_panic",
                },
                "RawCapTests": {
                    "test_the_cap_is_judged_before_the_scan_even_with_an_expired_budget",
                },
            },
        }
        def routes(tree):
            routed = {}
            for node in tree.body:
                if not isinstance(node, ast.ClassDef):
                    continue
                tests = {member.name for member in node.body
                         if isinstance(member, (ast.FunctionDef, ast.AsyncFunctionDef))
                         and member.name.startswith("test_")}
                class_route = any(
                    isinstance(member, ast.Assign)
                    and any(isinstance(target, ast.Name) and target.id == "ctl_binary_selector"
                            for target in member.targets)
                    and isinstance(member.value, ast.Call)
                    and isinstance(member.value.func, ast.Name) and member.value.func.id == "staticmethod"
                    and len(member.value.args) == 1 and isinstance(member.value.args[0], ast.Name)
                    and member.value.args[0].id == "debug_binary"
                    for member in node.body
                )
                method_route = {
                    member.name for member in node.body
                    if isinstance(member, (ast.FunctionDef, ast.AsyncFunctionDef))
                    and member.name.startswith("test_")
                    and any(isinstance(decorator, ast.Name) and decorator.id == "debug_ctl"
                            for decorator in member.decorator_list)
                }
                if class_route:
                    routed[node.name] = tests
                elif method_route:
                    routed[node.name] = method_route
            return routed

        test_directory = ctl_support.ROOT / "tests"
        actual = {}
        for path in sorted(test_directory.glob("test_*.py")):
            routed = routes(ast.parse(path.read_text(encoding="utf-8")))
            if routed:
                actual[path.name] = routed
        self.assertEqual(set(actual), set(expected))
        self.maxDiff = None
        self.assertEqual(actual, expected)


if __name__ == "__main__":
    unittest.main()
