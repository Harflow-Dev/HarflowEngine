"""Mock-only bounds tests for the private D16 Python support protocol."""
import os
import tempfile
import time
import unittest
import hashlib
from unittest import mock

from d16_runtime.policy import CustodyError
from d16_runtime.protocol import finite_json, read_record
from d16_runtime.observer import Observer


class ProtocolTests(unittest.TestCase):
    def test_record_framing_is_bounded_and_requires_newline(self):
        read_fd, write_fd = os.pipe()
        try:
            os.write(write_fd, b"bounded\n")
            with os.fdopen(read_fd, "rb", buffering=0) as stream:
                self.assertEqual(read_record(stream, time.monotonic() + 1), b"bounded")
        finally:
            os.close(write_fd)

    def test_record_refuses_overflow_timeout_and_eof(self):
        read_fd, write_fd = os.pipe()
        try:
            os.write(write_fd, b"12345\n")
            with os.fdopen(read_fd, "rb", buffering=0) as stream:
                with self.assertRaisesRegex(CustodyError, "cap"):
                    read_record(stream, time.monotonic() + 1, cap=4)
        finally:
            os.close(write_fd)
        read_fd, write_fd = os.pipe()
        os.close(write_fd)
        with os.fdopen(read_fd, "rb", buffering=0) as stream:
            with self.assertRaisesRegex(CustodyError, "EOF"):
                read_record(stream, time.monotonic() + 1)
        read_fd, write_fd = os.pipe()
        with os.fdopen(read_fd, "rb", buffering=0) as stream:
            with self.assertRaisesRegex(CustodyError, "deadline"):
                read_record(stream, time.monotonic() - 1)
        os.close(write_fd)

    def test_json_requires_small_finite_object(self):
        self.assertEqual(finite_json(b'{"ok":true}'), {"ok": True})
        for payload, cap in ((b"[]", 8192), (b"NaN", 8192), (b'{"x":1}', 2), (b"{", 8192)):
            with self.subTest(payload=payload), self.assertRaises(CustodyError):
                finite_json(payload, cap=cap)


class ObserverSupportTests(unittest.TestCase):
    def helper_file(self):
        handle = tempfile.NamedTemporaryFile()
        handle.write(b"source-pinned-test-helper")
        handle.flush()
        return handle

    def test_wrong_source_digest_refuses_before_starting_helper(self):
        helper = self.helper_file()
        try:
            with mock.patch("d16_runtime.observer.subprocess.Popen") as popen:
                with self.assertRaisesRegex(CustodyError, "pin"):
                    Observer(helper.name, "0" * 64)
                popen.assert_not_called()
        finally:
            helper.close()

    def test_absolute_lifetime_and_request_count_are_hard_bounded(self):
        helper = self.helper_file()
        try:
            with mock.patch("d16_runtime.observer.subprocess.Popen") as popen:
                with self.assertRaisesRegex(CustodyError, "bounds"):
                    Observer(helper.name, "0" * 64, lifetime=301)
                popen.assert_not_called()
        finally:
            helper.close()

    def test_pinned_helper_close_waits_only_on_its_owned_child_handle(self):
        helper = self.helper_file()
        child_input = tempfile.TemporaryFile()
        child = mock.Mock()
        child.stdin = child_input
        child.wait.return_value = 0
        helper.seek(0)
        digest = hashlib.file_digest(helper, "sha256").hexdigest()
        helper.seek(0)
        try:
            with mock.patch("d16_runtime.observer.subprocess.Popen", return_value=child):
                observer = Observer(helper.name, digest)
                with mock.patch("os.waitpid") as waitpid:
                    self.assertEqual(observer.close(), 0)
                    waitpid.assert_not_called()
            child.wait.assert_called_once_with(timeout=2)
        finally:
            helper.close()

    def test_observer_request_count_limit_refuses_before_pipe_write(self):
        helper = self.helper_file()
        child_input = tempfile.TemporaryFile()
        child = mock.Mock()
        child.stdin = child_input
        helper.seek(0)
        digest = hashlib.file_digest(helper, "sha256").hexdigest()
        helper.seek(0)
        try:
            with mock.patch("d16_runtime.observer.subprocess.Popen", return_value=child):
                observer = Observer(helper.name, digest)
                observer.requests = 512
                with self.assertRaisesRegex(CustodyError, "bounds"):
                    observer.request("sample 123")
                self.assertEqual(os.fstat(child_input.fileno()).st_size, 0)
        finally:
            helper.close()
            child_input.close()


if __name__ == "__main__":
    unittest.main()
