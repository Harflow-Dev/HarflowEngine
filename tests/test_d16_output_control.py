"""Mode routing and staged healthy output-control regressions."""
import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import driver, output_control
from d16_runtime.case import load_spec
from d16_runtime.policy import CustodyError
from d16_output_support import _Guardian, _baseline, _checkpoint, _gated


class OutputControlTests(unittest.TestCase):
    def test_prepare_binds_supported_mode_and_rejects_unknown_mode(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory).resolve()
            ctl, observer = parent / "ctl", parent / "observer"
            ctl.write_bytes(b"ctl")
            observer.write_bytes(b"observer")
            digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
            with mock.patch("d16_runtime.driver.pin", side_effect=lambda path, _digest: Path(path)):
                _, spec = driver.prepare(parent, ctl, digest(ctl), observer,
                                         digest(observer), "a" * 40, "output-control")
                contents = json.loads(spec.read_text())
                self.assertEqual(contents["mode"], "output-control")
                self.assertEqual(contents["subject_source_commit"], "a" * 40)
                with self.assertRaisesRegex(CustodyError, "case mode"):
                    driver.prepare(parent, ctl, digest(ctl), observer, digest(observer),
                                   "a" * 40, "unknown")
                _, legacy = driver.prepare(parent, ctl, digest(ctl), observer,
                                           digest(observer), "a" * 40)
                self.assertEqual(json.loads(legacy.read_text())["mode"], "normal")

    def test_spec_loader_refuses_missing_and_unknown_mode(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            (base / ".d16-case").write_text("c" * 32)
            spec = base / "spec.json"
            for contents in ({"nonce": "c" * 32},
                             {"nonce": "c" * 32, "mode": "unknown"}):
                spec.write_text(json.dumps(contents))
                spec.chmod(0o600)
                with self.subTest(contents=contents):
                    with self.assertRaisesRegex(CustodyError, "^case mode$"):
                        load_spec(spec)

    def test_driver_refuses_cli_mode_that_differs_from_case_spec_before_launch(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            spec = base / "spec.json"
            spec.write_text(json.dumps({"mode": "normal"}))
            with mock.patch("d16_runtime.driver.subprocess.Popen") as popen:
                with self.assertRaisesRegex(CustodyError, "driver/spec mode differs"):
                    driver.run(base, spec, "output-control")
                popen.assert_not_called()

    def test_driver_routes_output_control_finish_and_requires_healthy_receipt(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            spec = base / "spec.json"
            spec.write_text(json.dumps({"mode": "output-control"}))
            (base / "receipt.json").write_text(json.dumps({
                "cleanup": "settled", "measurement": "healthy_output_control",
                "fault_armed": False,
            }))
            child = mock.Mock()
            child.stdin.closed = False
            child.stdout = mock.Mock()
            child.pid = 123
            child.poll.return_value = 0
            child.wait.return_value = 0
            child.stdin.close.side_effect = lambda: setattr(child.stdin, "closed", True)
            with mock.patch("d16_runtime.driver.subprocess.Popen", return_value=child), \
                 mock.patch("d16_runtime.driver.read_record",
                            side_effect=(b"D16-GUARDIAN ready", b"D16-GUARDIAN final {}")):
                result = driver.run(base, spec, "output-control")
            self.assertEqual((result["status"], result["case"]), ("pass", "output-control"))
            child.stdin.write.assert_called_once_with(b"finish\n")
            child.wait.assert_called_once()
            self.assertEqual(json.loads((base / "driver.json").read_text())["mode"],
                             "output-control")

    def test_control_orders_baseline_output_checkpoint_and_result(self):
        nonce = "d" * 32
        guardian = _Guardian()
        guardian.spec["nonce"] = nonce
        baseline_data = _baseline(nonce)
        guardian.init_length = len(baseline_data)
        baseline = _checkpoint(1, baseline_data, 1, len(baseline_data))
        gated_data = _gated(nonce)
        gated = _checkpoint(2, gated_data, 2, len(gated_data))
        reply = (nonce + " output-written " + str(len(gated_data) - len(baseline_data))).encode()
        with mock.patch.object(output_control, "checkpoint", side_effect=(baseline, gated)), \
             mock.patch.object(output_control, "_reply", return_value=reply):
            output_control.run_control(guardian)
        self.assertEqual(guardian.control.sendall.call_args_list, [
            mock.call((nonce + " output\n").encode()),
            mock.call((nonce + " result\n").encode()),
        ])
        args, kwargs = guardian.completion.call_args
        self.assertEqual(args, ())
        self.assertIsInstance(kwargs["deadline"], float)
        self.assertFalse(kwargs["release"])
        self.assertLessEqual(kwargs["deadline"], guardian.deadline)
        stages = [values["stage"] for event, values in guardian.audit.records
                  if event == "output-checkpoint"]
        self.assertEqual(stages, ["baseline", "gated"])

    def test_driver_disconnect_at_baseline_prevents_output_gate(self):
        guardian = _Guardian(events=(True,))
        guardian.init_length = len(_baseline(guardian.spec["nonce"]))
        with mock.patch.object(output_control, "checkpoint") as checkpoint:
            with self.assertRaisesRegex(CustodyError, "driver EOF"):
                output_control.run_control(guardian)
        checkpoint.assert_not_called()
        guardian.control.sendall.assert_not_called()
        guardian.completion.assert_not_called()

    def test_driver_disconnect_at_output_release_check_sends_no_output(self):
        nonce = "f" * 32
        guardian = _Guardian(events=(False, False, True))
        guardian.spec["nonce"] = nonce
        baseline_data = _baseline(nonce)
        guardian.init_length = len(baseline_data)
        baseline = _checkpoint(1, baseline_data, 1, len(baseline_data))
        with mock.patch.object(output_control, "checkpoint", return_value=baseline):
            with self.assertRaisesRegex(CustodyError, "driver EOF"):
                output_control.run_control(guardian)
        guardian.control.sendall.assert_not_called()

    def test_driver_disconnect_during_post_output_publication_prevents_result_gate(self):
        nonce = "e" * 32
        guardian = _Guardian(events=(False, False, False, False, True))
        guardian.spec["nonce"] = nonce
        baseline_data = _baseline(nonce)
        guardian.init_length = len(baseline_data)
        baseline = _checkpoint(1, baseline_data, 1, len(baseline_data))
        with mock.patch.object(output_control, "checkpoint", side_effect=(
                baseline, output_control.PublicationPending("pending"))), \
             mock.patch.object(output_control, "_reply",
                               return_value=(nonce + " output-written 32").encode()):
            with self.assertRaisesRegex(CustodyError, "driver disconnected during capture wait"):
                output_control.run_control(guardian)
        guardian.control.sendall.assert_called_once_with((nonce + " output\n").encode())
        guardian.completion.assert_not_called()
