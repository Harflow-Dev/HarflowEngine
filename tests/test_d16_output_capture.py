"""Schema-pinned lifecycle and raw-file observation regressions."""
import json
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from d16_runtime import output_capture, output_control
from d16_runtime import held_output_capture_core as output_core
from d16_runtime import mounted_layout
from d16_runtime.case import Audit
from d16_runtime.policy import CustodyError, Identity
from d16_output_support import (_capture_fixture, _observation, _update_lifecycle,
                                _update_ownership)


class OutputCaptureTests(unittest.TestCase):
    def test_legacy_mounted_checkpoint_keeps_both_layout_bookends(self):
        with tempfile.TemporaryDirectory() as directory:
            base, _database, binding, roles, _stdout, _stderr = _capture_fixture(directory)
            layout = {"payload": {"device": base.stat().st_dev}}
            with mock.patch.object(mounted_layout, "layout_checkpoint") as check_layout:
                output_capture.checkpoint(base, binding, roles, mounted_layout=layout)
            self.assertEqual(check_layout.call_args_list, [
                mock.call(base, layout), mock.call(base, layout)])

        with tempfile.TemporaryDirectory() as directory:
            base, _database, binding, roles, _stdout, _stderr = _capture_fixture(directory)
            layout = {"payload": {"device": base.stat().st_dev}}
            changed = CustodyError("overlay changed after capture")
            with mock.patch.object(mounted_layout, "layout_checkpoint",
                                   side_effect=(None, changed)) as check_layout, \
                 mock.patch.object(output_capture, "_checkpoint",
                                   wraps=output_capture._checkpoint) as capture:
                with self.assertRaisesRegex(CustodyError, "overlay changed after capture"):
                    output_capture.checkpoint(base, binding, roles,
                                              mounted_layout=layout)
            self.assertEqual(check_layout.call_count, 2)
            capture.assert_called_once_with(base, binding, roles, None, layout)

    def test_checkpoint_audit_persists_lifecycle_observation_without_raw_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            base, _, binding, roles, _, _ = _capture_fixture(directory)
            checkpoint = output_capture.checkpoint(base, binding, roles)
            audit = Audit(Path(directory))
            try:
                output_control._audit(type("GuardianStub", (), {"audit": audit})(),
                                      "baseline", checkpoint)
            finally:
                audit.close()
            record = json.loads((Path(directory) / "custody.jsonl").read_text())
        self.assertEqual(record["event"], "output-checkpoint")
        self.assertEqual(record["stage"], "baseline")
        self.assertEqual(record["observation_source"], "schema9-lifecycle-ownership-v1")
        self.assertIsInstance(record["observed_at"], (int, float))
        self.assertIsInstance(record["at"], (int, float))
        self.assertEqual(record["owner"]["pid"], roles["owner"]["identity"].pid)
        self.assertEqual(record["fake"]["pid"], roles["fake"]["identity"].pid)
        self.assertNotIn("stdout_eof", record)
        self.assertNotIn("stderr_eof", record)
        self.assertNotIn("data", record["stdout"])
        self.assertNotIn("data", record["stderr"])

    def test_raw_snapshot_rejects_escape_symlink_and_oversize(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            outside = base.parent / (base.name + "-outside")
            outside.write_bytes(b"safe")
            try:
                with self.assertRaises(CustodyError):
                    output_capture.snapshot(base, outside)
                oversized = base / "large.raw"
                oversized.write_bytes(b"x" * (output_capture.CAP + 1))
                with self.assertRaisesRegex(CustodyError, "type/size"):
                    output_capture.snapshot(base, oversized)
                target = base / "target.raw"
                target.write_bytes(b"x")
                link = base / "link.raw"
                link.symlink_to(target)
                with self.assertRaises(OSError):
                    output_capture.snapshot(base, link)
            finally:
                outside.unlink(missing_ok=True)

    def test_retryable_sqlite_busy_lock_codes_and_hard_generation_refusal(self):
        with tempfile.TemporaryDirectory() as directory:
            base, _, binding, roles, _, _ = _capture_fixture(directory)
            retryable = (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED,
                         sqlite3.SQLITE_BUSY | 0x100, sqlite3.SQLITE_LOCKED | 0x100)
            for code in retryable:
                error = sqlite3.OperationalError("temporary lock")
                error.sqlite_errorcode = code
                with self.subTest(code=code), \
                     mock.patch.object(output_core, "_record", side_effect=error):
                    with self.assertRaises(output_capture.PublicationPending):
                        output_capture.checkpoint(base, binding, roles)

            error = sqlite3.OperationalError("not retryable")
            error.sqlite_errorcode = sqlite3.SQLITE_ERROR
            with mock.patch.object(output_core, "_record", side_effect=error):
                with self.assertRaisesRegex(CustodyError, "lifecycle query failed"):
                    output_capture.checkpoint(base, binding, roles)

        with tempfile.TemporaryDirectory() as directory:
            _, database, binding, roles, _, _ = _capture_fixture(
                directory, meta_generation="f" * 32)
            with self.assertRaisesRegex(CustodyError, "ownership generation/version pin"):
                output_capture._record(database, binding, roles)

    def test_schema9_lifecycle_and_ownership_registration_refusals(self):
        cases = (
            ("lifecycle lag", {"lifecycle_rows": 0}, output_capture.PublicationPending,
             "lifecycle not published"),
            ("ambiguous ownership", {"ownership_rows": 2}, CustodyError,
             "lifecycle binding/types differ"),
            ("schema", {"schema": 8}, CustodyError, "lifecycle schema pin"),
            ("ownership meta version", {"meta_version": 2}, CustodyError,
             "ownership generation/version pin"),
            ("store generation", {"store_generation": "f" * 32}, CustodyError,
             "ownership generation/version pin"),
            ("lifecycle attempt", {"lifecycle_attempt": "f" * 32}, CustodyError,
             "lifecycle binding/types differ"),
            ("lifecycle generation", {"lifecycle_generation": "f" * 32}, CustodyError,
             "lifecycle binding/types differ"),
            ("ownership attempt", {"ownership_attempt": "f" * 32}, CustodyError,
             "lifecycle binding/types differ"),
            ("ownership generation", {"ownership_generation": "f" * 32}, CustodyError,
             "lifecycle binding/types differ"),
            ("cancel sequence", {"cancel_seq": 1}, CustodyError,
             "lifecycle binding/types differ"),
            ("cancel reason", {"cancel_reason": "cancelled"}, CustodyError,
             "lifecycle binding/types differ"),
            ("cancel timestamp", {"cancel_at": 1}, CustodyError,
             "lifecycle binding/types differ"),
            ("ownership cancelled", {"cancelled": 1}, CustodyError,
             "lifecycle binding/types differ"),
            ("unaccepted phase", {"phase": 1}, CustodyError,
             "lifecycle binding/types differ"),
            ("negative lifecycle revision", {"lifecycle_revision": -1}, CustodyError,
             "lifecycle binding/types differ"),
        )
        for label, options, error_type, reason in cases:
            with self.subTest(label=label), tempfile.TemporaryDirectory() as directory:
                _, database, binding, roles, _, _ = _capture_fixture(directory, **options)
                with self.assertRaisesRegex(error_type, reason):
                    output_capture._record(database, binding, roles)

        for key in ("owner", "fake"):
            with self.subTest(identity=key), tempfile.TemporaryDirectory() as directory:
                _, database, binding, roles, _, _ = _capture_fixture(directory)
                roles[key]["identity"] = Identity(
                    202, 1, 2, "12345678-1234-4234-8234-123456789abc")
                with self.assertRaisesRegex(CustodyError, "lifecycle binding/types differ"):
                    output_capture._record(database, binding, roles)

        with tempfile.TemporaryDirectory() as directory:
            base, _, binding, roles, _, _ = _capture_fixture(directory, phase=3)
            self.assertEqual(output_capture.checkpoint(base, binding, roles)["ownership_phase"], 3)

    def test_archived_post_abort_observation_is_refused_and_pre_result_bytes_decode(self):
        archived = "-\nc74\n1\n1\n0\n121\n0\n0\n0\n0\n0\n-\n621\n0\n-"
        self.assertFalse(archived.endswith("\n"))
        with self.assertRaisesRegex(CustodyError, "non-pre-result lifecycle observation"):
            output_capture.decode_observation(archived)
        valid = output_capture.decode_observation(
            "-\nu\n0\n1\n0\n121\n0\n0\n0\n0\n0\n-\n621\n0\n-")
        self.assertEqual(valid["stdout_offset"], 121)
        self.assertEqual(valid["stderr_offset"], 0)
        self.assertTrue(valid["input_closed"])
        self.assertFalse(valid["loss"])
        self.assertFalse(valid["observation_gap"])
        self.assertFalse(valid["event_projection_truncated"])
        self.assertFalse(valid["result_committed"])
        self.assertEqual(valid["exit"], "unobserved")

    def test_decoder_refuses_terminal_loss_gap_truncation_and_invalid_bytes(self):
        bad = (
            ("committed result", {"result": "result"}, "non-pre-result lifecycle observation"),
            ("exit code", {"exit": "c74"}, "non-pre-result lifecycle observation"),
            ("drained", {"drained": 1}, "non-pre-result lifecycle observation"),
            ("loss", {"loss": 1}, "non-pre-result lifecycle observation"),
            ("gap", {"gap": 1}, "non-pre-result lifecycle observation"),
            ("projection truncation", {"truncated": 1}, "non-pre-result lifecycle observation"),
            ("malformed offset", {"stdout_offset": "01"}, "invalid lifecycle observation"),
            ("trailing newline", {}, None),
        )
        for label, changes, reason in bad:
            with self.subTest(label=label):
                values = {"stdout_offset": 5}
                values.update(changes)
                encoded = _observation(**values)
                if label == "trailing newline":
                    encoded += "\n"
                if reason is None:
                    with self.assertRaises(CustodyError):
                        output_capture.decode_observation(encoded)
                else:
                    with self.assertRaisesRegex(CustodyError, reason):
                        output_capture.decode_observation(encoded)

    def test_init_lag_is_retryable_even_when_ownership_revision_is_ahead(self):
        with tempfile.TemporaryDirectory() as directory:
            base, database, binding, roles, stdout_path, _ = _capture_fixture(
                directory, stdout=b"", observation=_observation(0), lifecycle_revision=3,
                ownership_revision=8, phase=2)
            first = output_capture._record(database, binding, roles)
            self.assertLess(first["lifecycle_revision"], first["ownership_revision"])
            with self.assertRaisesRegex(output_capture.PublicationPending,
                                        "baseline stdout pending"):
                output_capture.checkpoint(base, binding, roles)

    def test_released_window_allows_input_closure_but_requires_same_ownership_and_advancing_lifecycle(self):
        with tempfile.TemporaryDirectory() as directory:
            base, database, binding, roles, stdout_path, _ = _capture_fixture(
                directory, lifecycle_revision=4, ownership_revision=8, phase=2)
            previous = output_capture.checkpoint(base, binding, roles)
            with stdout_path.open("ab") as stream:
                stream.write(b"more\n")
            observation = _observation(stdout_path.stat().st_size, input_closed=1)
            _update_lifecycle(database, binding["task"], 5, observation)
            current = output_capture.checkpoint(base, binding, roles, previous)
            self.assertEqual(current["lifecycle_revision"], 5)
            self.assertEqual(current["ownership_revision"], 8)
            self.assertEqual(current["ownership_phase"], 2)
            self.assertTrue(current["input_closed"])
            self.assertNotIn("stdout_eof", current)
            self.assertNotIn("stderr_eof", current)

            with self.assertRaisesRegex(output_capture.PublicationPending,
                                        "lifecycle progress pending"):
                output_capture.checkpoint(base, binding, roles, current)

            _update_ownership(database, binding["operation"], 9, 2)
            with stdout_path.open("ab") as stream:
                stream.write(b"next\n")
            _update_lifecycle(database, binding["task"], 6,
                              _observation(stdout_path.stat().st_size, input_closed=1))
            with self.assertRaisesRegex(CustodyError, "ownership changed between checkpoints"):
                output_capture.checkpoint(base, binding, roles, current)

        with tempfile.TemporaryDirectory() as directory:
            base, database, binding, roles, stdout_path, _ = _capture_fixture(
                directory, phase=2)
            previous = output_capture.checkpoint(base, binding, roles)
            with stdout_path.open("ab") as stream:
                stream.write(b"more\n")
            _update_ownership(database, binding["operation"], 7, 3)
            _update_lifecycle(database, binding["task"], 5,
                              _observation(stdout_path.stat().st_size))
            with self.assertRaisesRegex(CustodyError, "ownership changed between checkpoints"):
                output_capture.checkpoint(base, binding, roles, previous)

        with tempfile.TemporaryDirectory() as directory:
            base, database, binding, roles, stdout_path, _ = _capture_fixture(directory)
            previous = output_capture.checkpoint(base, binding, roles)
            with stdout_path.open("ab") as stream:
                stream.write(b"more\n")
            _update_lifecycle(database, binding["task"], 3,
                              _observation(stdout_path.stat().st_size))
            with self.assertRaisesRegex(CustodyError, "lifecycle revision regressed"):
                output_capture.checkpoint(base, binding, roles, previous)

    def test_offsets_and_raw_identity_prefix_stderr_and_device_are_bounded(self):
        with tempfile.TemporaryDirectory() as directory:
            base, _, binding, roles, _, _ = _capture_fixture(
                directory, observation=_observation(99))
            with self.assertRaisesRegex(CustodyError, "lifecycle offset beyond raw"):
                output_capture.checkpoint(base, binding, roles)

        with tempfile.TemporaryDirectory() as directory:
            base, database, binding, roles, stdout_path, stderr_path = _capture_fixture(directory)
            previous = output_capture.checkpoint(base, binding, roles)
            original_stat = Path.stat

            def foreign_root_device(path, *args, **kwargs):
                info = original_stat(path, *args, **kwargs)
                return SimpleNamespace(st_dev=info.st_dev + 1) if path == base else info

            with mock.patch.object(Path, "stat", foreign_root_device):
                with self.assertRaisesRegex(CustodyError, "healthy no-image layout differs"):
                    output_capture.checkpoint(base, binding, roles)

            replacement = stdout_path.with_suffix(".next")
            replacement.write_bytes(stdout_path.read_bytes() + b"more\n")
            stdout_path.unlink()
            replacement.rename(stdout_path)
            with closing(sqlite3.connect(database)) as connection:
                current = stdout_path.stat()
                observation = _observation(current.st_size)
                connection.execute("UPDATE lifecycle_records SET revision=5, observation=?",
                                   (observation,))
                connection.commit()
            with self.assertRaisesRegex(CustodyError, "raw identity changed between checkpoints"):
                output_capture.checkpoint(base, binding, roles, previous)

        with tempfile.TemporaryDirectory() as directory:
            base, database, binding, roles, stdout_path, _ = _capture_fixture(directory)
            previous = output_capture.checkpoint(base, binding, roles)
            stdout_path.write_bytes(b"X" + stdout_path.read_bytes()[1:])
            _update_lifecycle(database, binding["task"], 5,
                              _observation(stdout_path.stat().st_size))
            with self.assertRaisesRegex(CustodyError, "stdout prefix changed"):
                output_capture.checkpoint(base, binding, roles, previous)

        with tempfile.TemporaryDirectory() as directory:
            base, database, binding, roles, _, stderr_path = _capture_fixture(directory)
            previous = output_capture.checkpoint(base, binding, roles)
            with stderr_path.open("ab") as stream:
                stream.write(b"x")
            _update_lifecycle(database, binding["task"], 5,
                              _observation(5, stderr_offset=1))
            with self.assertRaisesRegex(CustodyError, "stderr present during stdout interval"):
                output_capture.checkpoint(base, binding, roles, previous)

        with tempfile.TemporaryDirectory() as directory:
            base, database, binding, roles, _, _ = _capture_fixture(directory)
            previous = output_capture.checkpoint(base, binding, roles)
            moved = database.with_suffix(".next")
            moved.write_bytes(database.read_bytes())
            database.unlink()
            moved.rename(database)
            with self.assertRaisesRegex(CustodyError, "database identity changed between checkpoints"):
                output_capture.checkpoint(base, binding, roles, previous)
