"""Temporary-directory tests for exclusive bounded evidence capture."""

import hashlib
import json
import os
import stat
import tempfile
import unittest
from unittest.mock import patch

from d16_runtime.pid_trace_capture import Capture
from d16_runtime.pid_trace_host import Refusal


class CaptureTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.case = os.path.realpath(os.path.join(self.temp.name, "case"))
        os.mkdir(self.case, 0o700)
        os.chmod(self.case, 0o700)
        self.uid = os.getuid()
        self.capture = Capture(self.case, uid=self.uid)

    def make_case(self, name):
        path = os.path.realpath(os.path.join(self.temp.name, name))
        os.mkdir(path, 0o700)
        os.chmod(path, 0o700)
        return path

    def replace_journal_name(self, capture):
        journal = os.path.join(capture.case, "host-journal.jsonl")
        with open(journal, "rb") as source:
            original = source.read()
        os.rename(journal, os.path.join(capture.case, "held-original.jsonl"))
        descriptor = os.open(journal, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        try:
            self.assertEqual(os.write(descriptor, original), len(original))
        finally:
            os.close(descriptor)
        return original

    def tearDown(self):
        if not self.capture.closed:
            self.capture.close()
        self.temp.cleanup()

    def test_constructor_requires_existing_private_case_and_creates_no_directory(self):
        missing = os.path.join(self.temp.name, "missing")
        with self.assertRaises((OSError, Refusal)):
            Capture(missing, uid=self.uid)
        self.assertFalse(os.path.exists(missing))
        with self.assertRaises(Refusal):
            Capture(self.case, uid=self.uid + 1)
        self.assertEqual(stat.S_IMODE(os.stat(self.case).st_mode), 0o700)

    def test_journal_and_raw_bytes_are_exclusive_private_and_hash_verifiable(self):
        self.capture.journal({"event": "sample", "pid": 456})
        payload = b"trace-prefix\n"
        self.capture.raw("trace_stdout", payload)
        manifest = self.capture.verify()
        receipt = manifest["trace_stdout"]
        self.assertEqual(receipt, dict(bytes=len(payload), sha256=hashlib.sha256(payload).hexdigest()))
        journal = (json.dumps({"event": "sample", "pid": 456},
                              separators=(",", ":")).encode() + b"\n")
        self.assertEqual(manifest["host-journal"], dict(
            bytes=len(journal), sha256=hashlib.sha256(journal).hexdigest()))
        for name in ("host-journal.jsonl", "trace_stdout.raw"):
            metadata = os.stat(os.path.join(self.case, name), follow_symlinks=False)
            self.assertTrue(stat.S_ISREG(metadata.st_mode))
            self.assertEqual(metadata.st_uid, self.uid)
            self.assertEqual(stat.S_IMODE(metadata.st_mode), 0o600)
            self.assertEqual(metadata.st_nlink, 1)
        self.capture.close()
        self.assertTrue(os.path.exists(os.path.join(self.case, "trace_stdout.raw")))

    def test_existing_and_symlink_raw_entries_refuse_without_touching_target(self):
        existing = os.path.join(self.case, "helper_stderr.raw")
        with open(existing, "wb") as target:
            target.write(b"keep")
        with self.assertRaises((FileExistsError, Refusal)):
            self.capture.raw("helper_stderr", b"new")
        self.assertTrue(self.capture.failed)
        with open(existing, "rb") as source:
            self.assertEqual(source.read(), b"keep")

        self.capture.close()
        second = Capture(self.make_case("case2"), uid=self.uid)
        outside = os.path.join(self.temp.name, "outside")
        with open(outside, "wb") as target:
            target.write(b"untouched")
        link = os.path.join(second.case, "trace_stderr.raw")
        os.symlink(outside, link)
        with self.assertRaises((FileExistsError, Refusal)):
            second.raw("trace_stderr", b"attack")
        with open(outside, "rb") as source:
            self.assertEqual(source.read(), b"untouched")
        second.close()

    def test_external_raw_mutation_refuses_append_and_verify(self):
        self.capture.raw("trace_stdout", b"first")
        path = os.path.join(self.case, "trace_stdout.raw")
        with open(path, "ab") as evidence:
            evidence.write(b"outside")
        with self.assertRaises(Refusal):
            self.capture.raw("trace_stdout", b"later")
        self.assertTrue(self.capture.failed)

    def test_same_size_journal_mutation_is_detected_by_hash(self):
        self.capture.journal({"event": "original"})
        path = os.path.join(self.case, "host-journal.jsonl")
        with open(path, "r+b") as journal:
            original = journal.read()
            changed = (b"X" if original[:1] != b"X" else b"Y") + original[1:]
            self.assertEqual(len(changed), len(original))
            journal.seek(0)
            journal.write(changed)
            journal.flush()
        with self.assertRaises(Refusal):
            self.capture.verify()

    def test_replaced_journal_name_refuses_verify_and_future_append(self):
        self.capture.journal({"event": "original"})
        self.replace_journal_name(self.capture)
        with self.assertRaises(Refusal):
            self.capture.verify()

        second = Capture(self.make_case("case-replaced"), uid=self.uid)
        second.journal({"event": "original"})
        self.replace_journal_name(second)
        with self.assertRaises(Refusal):
            second.journal({"event": "later"})
        self.assertTrue(second.failed)
        second.close()

    def test_partial_write_and_budget_overrun_leave_sticky_failure(self):
        with patch("d16_runtime.pid_trace_capture.os.write", return_value=1):
            with self.assertRaises(Refusal):
                self.capture.raw("trace_stdout", b"payload")
        self.assertTrue(self.capture.failed)
        with self.assertRaises(Refusal):
            self.capture.journal({"later": True})

        self.capture.close()
        second = Capture(self.make_case("case3"), uid=self.uid)
        with self.assertRaises(Refusal):
            second.raw("trace_stdout", b"x" * (262144 + 1))
        self.assertTrue(second.failed)
        second.close()

    def test_journal_limits_and_existing_journal_refuse(self):
        self.capture.journal_records = 2048
        with self.assertRaises(Refusal):
            self.capture.journal({"event": "over_budget"})
        self.assertTrue(self.capture.failed)
        self.capture.close()

        with self.assertRaises((FileExistsError, Refusal)):
            Capture(self.case, uid=self.uid)


if __name__ == "__main__":
    unittest.main()
