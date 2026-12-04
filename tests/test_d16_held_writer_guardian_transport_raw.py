"""Mock-only tests for the non-decoding guardian transport observation."""

import hashlib
import inspect
import unittest

from d16_runtime.held_writer_guardian_transport_reader import (
    RawReceipt,
    RawReader,
    Reader,
)
from d16_runtime.held_writer_guardian_transport_codec import CodecError
from d16_runtime.policy import CustodyError
from test_d16_held_writer_guardian_transport_reader import (
    FakeFilesystem,
    setup_reader,
)


def setup_raw(*, raw=b'\xffnot-json\x00', fs=None):
    reader, _fs, guard, _encoded = setup_reader()
    fs = fs or FakeFilesystem(raw)
    binding = reader.binding
    return RawReader(binding, filesystem=fs, guard=guard), fs


class GuardianTransportRawReaderTests(unittest.TestCase):
    def test_returns_exact_nontext_bytes_identity_and_digest_after_two_reads(self):
        raw = b'\xffnot-json\x00\xfe'
        reader, fs = setup_raw(raw=raw)

        receipt = reader.read(reader.binding)

        self.assertEqual(receipt.raw, raw)
        self.assertEqual(receipt.file_identity, (7, 72, 503, 0o100600))
        self.assertEqual(receipt.sha256, hashlib.sha256(raw).hexdigest())
        self.assertEqual(set(vars(receipt)), {'raw', 'file_identity', 'sha256'})
        self.assertEqual(len(fs.opens), 2)
        self.assertEqual([record['fd'] for record in reader.reads], [20, 21])
        self.assertTrue(all(record['raw'] == raw and record['zero']
                            for record in reader.reads))
        self.assertEqual(fs.closes, [20, 21])

    def test_api_has_no_codec_expectation_or_decoded_receipt_field(self):
        self.assertEqual(tuple(inspect.signature(RawReader).parameters),
                         ('binding', 'filesystem', 'guard'))
        self.assertNotIn('decoded', RawReceipt.__dataclass_fields__)

    def test_rejects_size_outside_positive_codec_bound_before_second_open(self):
        for size in (0, 196609):
            with self.subTest(size=size):
                reader, fs = setup_raw(raw=b'x')
                fs.file_metadata = fs.file_metadata.__class__(
                    **{**vars(fs.file_metadata), 'st_size': size})
                with self.assertRaises(CustodyError):
                    reader.read(reader.binding)
                self.assertEqual(len(fs.opens), 1)
                self.assertEqual(fs.closes, [])

    def test_rejects_truncation_and_requires_an_actual_read_zero(self):
        reader, fs = setup_raw(raw=b'abc')
        fs.file_metadata = fs.file_metadata.__class__(
            **{**vars(fs.file_metadata), 'st_size': 4})
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.opens), 1)
        self.assertEqual(fs.closes, [])

        reader, fs = setup_raw(raw=b'abc')
        fs.zero = False
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.opens), 1)
        self.assertEqual(fs.closes, [])

    def test_requires_second_open_bytes_and_identity_to_match(self):
        reader, fs = setup_raw(raw=b'not-json')
        fs.second_raw = b'changed'
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.opens), 2)
        self.assertEqual(fs.closes, [])

    def test_pin_mismatch_refuses_before_open(self):
        reader, fs = setup_raw(raw=b'raw')
        binding = reader.binding
        reader.binding = binding.__class__(binding.parent_fd, binding.parent_path,
            (binding.parent_identity[0], 999, *binding.parent_identity[2:]),
            binding.recorder_fd, binding.recorder_name, binding.recorder_identity)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(fs.opens, [])

    def test_open_interruption_and_close_uncertainty_are_consumed_without_retry(self):
        reader, fs = setup_raw(raw=b'raw')
        interrupt = KeyboardInterrupt()
        fs.open_hook = lambda: setattr(reader.guard, 'interruption', interrupt)
        with self.assertRaises(KeyboardInterrupt):
            reader.read(reader.binding)
        self.assertEqual(reader.handles, [20])
        calls = len(fs.calls)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.calls), calls)

        reader, fs = setup_raw(raw=b'raw')
        fs.close_return = 0
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        calls = len(fs.calls)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.calls), calls)
        self.assertEqual(fs.closes, [20])
        self.assertEqual(reader.closed, [])

    def test_decoded_reader_still_refuses_invalid_first_read_before_reopen(self):
        reader, fs, _guard, _raw = setup_reader()
        fs.raw = b'not-json'
        fs.file_metadata = fs.file_metadata.__class__(
            **{**vars(fs.file_metadata), 'st_size': len(fs.raw)})
        with self.assertRaises(CodecError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.opens), 1)
        self.assertEqual(fs.closes, [])


if __name__ == '__main__':
    unittest.main()
