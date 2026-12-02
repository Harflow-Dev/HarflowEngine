"""The mounted wrapper runs only with injected effects and preserves failures."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import mounted, mounted_commands
from d16_runtime.policy import CustodyError


class _Host:
    def __init__(self):
        self.events = []
        self.fail_event = None

    def journal(self, event, **values):
        self.events.append((event, values))
        if event == self.fail_event:
            raise OSError("injected mounted result journal failure")

    def close(self):
        self.events.append(("close", {}))


class MountedOrchestrationTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.base = Path(self.temporary.name) / "case-exact"
        self.base.mkdir(mode=0o700)
        self.spec = self.base / "spec.json"
        self.spec.write_text("{}\n", encoding="utf-8")
        self.packet = {
            "case": str(self.base), "pins": {
                "ctl": {"path": "/pins/ctl", "sha256": "a" * 64},
                "observer": {"path": "/pins/observer", "sha256": "b" * 64},
                "initializer": {"path": "/pins/seed", "sha256": "c" * 64},
                "fake": {"path": "/fake", "sha256": "d" * 64},
            },
            "subject_source_commit": "e" * 40,
        }
        self.host = _Host()
        self.layout = {"version": 1, "root": {}, "database": [], "payload": {}}
        self.events = []

    def patch_successful_stages(self):
        self.stack = mock.patch.multiple(
            mounted,
            reserve_case=mock.DEFAULT,
            inspect_acl=mock.DEFAULT,
            prepare_reserved=mock.DEFAULT,
            _copy_pins=mock.DEFAULT,
            _copy_harness=mock.DEFAULT,
            _prepare=mock.DEFAULT,
            _initialize=mock.DEFAULT,
            create_mount=mock.DEFAULT,
            layout_checkpoint=mock.DEFAULT,
            acl_clean=mock.DEFAULT,
            _pins=mock.DEFAULT,
            attest=mock.DEFAULT,
            evidence=mock.DEFAULT,
            inventory=mock.DEFAULT,
            census=mock.DEFAULT,
            detach=mock.DEFAULT,
        )
        patches = self.stack.start()
        self.addCleanup(self.stack.stop)
        patches["reserve_case"].return_value = self.base
        patches["inspect_acl"].return_value = []
        patches["prepare_reserved"].return_value = (self.base, self.spec)
        patches["_initialize"].return_value = {
            "root": {"device": 1, "inode": 2},
            "database_identity": [1, 3],
        }
        patches["create_mount"].side_effect = lambda *args: (
            self.events.append("attach") or ("backing", {"payload": {"device": 2}}))
        patches["layout_checkpoint"].side_effect = lambda *args: self.events.append("layout")
        patches["acl_clean"].side_effect = lambda *args: self.events.append("acl")
        patches["attest"].side_effect = lambda *args: self.events.append("attest")
        patches["evidence"].return_value = (
            [{"event": "binding", "generation": "f" * 32, "task": "task-1",
              "attempt": "a" * 32}], {"guardian_exit": 0}, {"owner_pid": 505})
        patches["inventory"].return_value = {"top": [], "product_binding": None}
        patches["census"].side_effect = lambda *args: self.events.append("census")
        patches["detach"].side_effect = lambda *args: self.events.append("detach")
        return patches

    def test_happy_path_uses_output_control_and_orders_settlement_before_detach(self):
        patches = self.patch_successful_stages()
        actor_calls = []

        def actor(base, spec, mode):
            actor_calls.append((base, spec, mode))
            return {"guardian_exit": 0}

        with mock.patch.object(mounted_commands.subprocess, "Popen",
                               side_effect=AssertionError("real command escaped mocks")):
            result = mounted.execute(self.packet, host=self.host, actor=actor)

        self.assertEqual(result["status"], "pass", result.get("error"))
        self.assertFalse(result["fault_armed"])
        self.assertEqual(actor_calls, [(self.base, self.spec, "output-control")])
        self.assertEqual(self.events, ["acl", "attach", "layout", "acl", "attest", "census", "detach"])
        patches["reserve_case"].assert_called_once()
        self.assertIs(patches["reserve_case"].call_args.args[0], self.packet)
        self.assertTrue(callable(patches["reserve_case"].call_args.kwargs["acl_check"]))
        self.assertEqual(patches["acl_clean"].call_args_list, [
            mock.call(self.host, self.base),
            mock.call(self.host, self.base / "state" / "private-payload"),
        ])
        patches["detach"].assert_called_once()
        self.assertEqual(self.host.events[-1][0], "close")

    def test_attach_timeout_preserves_case_and_never_detaches_or_launches_actor(self):
        patches = self.patch_successful_stages()
        actor_calls = []
        patches["create_mount"].side_effect = CustodyError(
            "host command timeout/cap/warning/exit; preserve")
        result = mounted.execute(self.packet, host=self.host,
                                 actor=lambda *args: actor_calls.append(args))
        self.assertEqual(result["status"], "preserved")
        self.assertIn("timeout", result["error"])
        patches["detach"].assert_not_called()
        self.assertEqual(actor_calls, [])
        self.assertEqual(self.host.events[-3][0], "preserved")
        self.assertEqual(self.host.events[-1][0], "close")

    def test_failed_receipt_preserves_mounted_volume(self):
        patches = self.patch_successful_stages()
        patches["evidence"].side_effect = CustodyError("guardian exit or receipt unresolved")
        result = mounted.execute(self.packet, host=self.host,
                                 actor=lambda *args: {"guardian_exit": 1})
        self.assertEqual(result["status"], "preserved")
        patches["detach"].assert_not_called()

    def test_failed_census_preserves_mount_without_detach(self):
        patches = self.patch_successful_stages()
        patches["census"].side_effect = CustodyError("same-boot census unresolved")
        result = mounted.execute(self.packet, host=self.host,
                                 actor=lambda *args: {"guardian_exit": 0})
        self.assertEqual(result["status"], "preserved")
        self.assertIn("census", result["error"])
        patches["detach"].assert_not_called()

    def test_result_journal_failure_still_closes_host_and_never_detaches(self):
        patches = self.patch_successful_stages()
        patches["create_mount"].side_effect = CustodyError("attach refusal")
        self.host.fail_event = "mounted-result"
        result = mounted.execute(self.packet, host=self.host,
                                 actor=lambda *args: {"guardian_exit": 0})
        self.assertEqual(result["status"], "preserved")
        self.assertIn("mounted result journal failure", result["audit_error"])
        patches["detach"].assert_not_called()
        self.assertEqual(self.host.events[-1][0], "close")

    def test_static_packet_path_never_constructs_host_effects(self):
        packet_path = self.base / "candidate.json"
        packet_path.write_text(json.dumps(self.packet), encoding="utf-8")
        with mock.patch.object(sys, "argv", ["mounted", "--packet", str(packet_path)]), \
             mock.patch.object(mounted, "load_packet",
                               return_value=(self.packet, packet_path.read_bytes())), \
             mock.patch.object(mounted, "HostCommands",
                               side_effect=AssertionError("host commands created")), \
             mock.patch.object(mounted, "execute",
                               side_effect=AssertionError("execution selected")), \
             mock.patch("builtins.print"):
            self.assertEqual(mounted.main(), 0)


if __name__ == "__main__":
    unittest.main()
